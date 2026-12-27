<script lang="ts">
    import FriendlyError from './FriendlyError.svelte';
    import {appleServiceUnavailable as serviceUnavailable,usbCoverageIncomplete} from './usbSetup';
    import { onDestroy, createEventDispatcher } from 'svelte';
    import { invoke, convertFileSrc } from '@tauri-apps/api/core';
    import { listen } from '@tauri-apps/api/event';
    import VirtualPhotoGrid from './VirtualPhotoGrid.svelte';
    import PhotoViewer from './PhotoViewer.svelte';
    import { byteLabel, localDate, type PhotoTile } from './photoLayout';
    import { scanPollRetryDelay } from './scanPollRetry';
    export let devices:string[]=[];
    export let discovering=false;
    export let discoveryError='';
    export let archive:string;
    export let autoplayLive=true;export let usbNavigation=0;let lastUsbNavigation=0;
    $: if(usbNavigation!==lastUsbNavigation){lastUsbNavigation=usbNavigation;closeViewer()}
    export let decoderBootstrap='';
    export let active=true;
    const dispatch=createEventDispatcher();
    let storeError='',setupBusy=false;
    async function setupAppleDevices(){
        if(setupBusy||!appleServiceUnavailable)return;
        setupBusy=true;storeError='';
        try{
            if(!await invoke<boolean>('usb_setup_apple_devices'))storeError='Откройте Apple Devices и проверьте подключение снова.';
            dispatch('discover');
        }catch{storeError='Откройте Microsoft Store, чтобы установить Apple Devices.'}
        finally{setupBusy=false}
    }
    $: appleServiceUnavailable=serviceUnavailable(discoveryError);
    async function openAppleDevices(){
        storeError='';
        try{await invoke('usb_open_apple_devices')}catch{storeError='Откройте Microsoft Store и найдите Apple Devices от Apple.'}
    }
    type UsbFile={path:string;name:string;size:number;modified:number;rel:string;iso:string};
    type Meta={favorite:boolean|null;live_photo:boolean;companion:string|null;captured:number|null;timezone:number|null;local_iso:string|null;primary?:boolean};
    type Phase='idle'|'metadata'|'scanning'|'done'|'needs_raw'|'error'|'cancelled';
    type GalleryCounts={dcim_db_rows?:number|null;excluded_db_rows?:number|null;visible_db_rows?:number|null;visible_live_rows?:number|null;non_dcim_db_rows?:number|null;non_dcim_visible_rows?:number|null;loaded_primary_db_rows?:number|null;loaded_resources:number;loaded_photos:number;loaded_videos:number;loaded_live_candidates:number;loaded_items:number;visible_db_missing?:number|null;visible_db_not_listed?:number|null;visible_db_listed_not_importable?:number|null;scanned_candidates:number;excluded_or_unknown:number};
    type EnqueueProgress={request:string;prepared:number;total:number;committed:boolean};
    type CollectionCapabilities={user_albums:boolean;persons:boolean;coordinates:boolean;memories:boolean;media_subtypes:boolean;album_order:boolean};
    type Poll={collection_capabilities?:CollectionCapabilities|null;counts?:GalleryCounts;phase:Phase;metadata_available:boolean|null;files:UsbFile[];media:Record<string,Meta>;next_offset:number;loaded:number;error:string|null};
    type Preview={kind:'image'|'video'|'unavailable';path:string|null;data:string|null;quality:'original'|'thumbnail'|'compatible'|'unavailable';message:string|null;companion:string|null};
    let device='',token='',generation=0,phase:Phase='idle',raw=false,metadata:boolean|null=null,offset=0,loaded=0;
    let files:UsbFile[]=[];const fileMap=new Map<string,UsbFile>();const metaMap=new Map<string,Meta>();
    let filter='all',density=146,selected=new Set<string>(),selectMode=false,allMode=false;
    let error='',importing=false,queuedCount=0,preparedCount=0,importTotal=0,disposed=false;
    let counts:GalleryCounts|null=null,collectionCapabilities:CollectionCapabilities|null=null,showScanDetails=false;
    let pollTimer:ReturnType<typeof setTimeout>|undefined,thumbTimer:ReturnType<typeof setTimeout>|undefined;
    let scanStartedAt=0;
    let thumbs:Record<string,string|null>={},wanted:string[]=[],thumbBusy=false;
    const cache=new Map<string,string|null>();const retries=new Map<string,{attempts:number;due:number}>();const CACHE_LIMIT=192;
    let viewerId='',viewerRequest='',viewerImage:string|null=null,viewerVideo:string|null=null,viewerPoster:string|null=null,viewerFallback:string|null=null;
    let viewerBusy=false,viewerQuality='',viewerMessage='',viewerCompanion:string|null=null,playingLive=false;
    let previewGeneration=0;
    let rescanConfirm=false,deleteDialog=false,deleteBusy=false,deleteMessage="",deleteState="",deleteTicket=0;
    type DeleteCapability={state:string;driver_delete:boolean|null;message:string};
    const video=(f:UsbFile)=>/\.(mov|mp4|m4v|avi|webm)$/i.test(f.name);
    // A reciprocal unindexed MOV is a resource candidate, not a second
    // Apple logical object. Embedded UUID verification remains backend-only.
    function candidateMotion(f:UsbFile){
        const m=metaMap.get(f.path),still=m?.companion?fileMap.get(m.companion):undefined;
        const mate=still?metaMap.get(still.path):undefined;
        return m?.primary===false&&m.live_photo===true&&/\.mov$/i.test(f.name)&&!!still&&!video(still)&&mate?.primary===true&&mate.live_photo===true&&mate.companion===f.path;
    }
    function matches(f:UsbFile,filter:string){
        if(filter==='files')return true;
        if(candidateMotion(f))return false;
        const m=metaMap.get(f.path),live=m?.primary!==false&&m?.live_photo===true&&!video(f);
        return filter==='all'||(filter==='photo'?!video(f):filter==='video'?video(f):filter==='favorite'?m?.favorite===true:live);
    }
    function day(f:UsbFile){const m=metaMap.get(f.path);return (m?.local_iso??(m?.captured!=null?new Date(m.captured*1000).toISOString():f.iso)).slice(0,10)}
    function toTiles(list:UsbFile[]):PhotoTile[]{return list.map(f=>({id:f.path,name:f.name,day:day(f),kind:video(f)?'video':'photo',live:metaMap.get(f.path)?.primary!==false&&metaMap.get(f.path)?.live_photo===true&&!video(f),favorite:metaMap.get(f.path)?.favorite===true,size:f.size,label:video(f)?'Видео':'Фото'}))}
    $: logicalCount=files.filter(f=>matches(f,'all')).length;
    $: countUnit=raw||metadata!==true?'файлов':'объектов';
    $: selectedIncludesMotion=files.length>0&&[...selected].some(id=>{const f=fileMap.get(id);return !!f&&candidateMotion(f)});
    $: selectionUnit=raw||metadata!==true||filter==='files'||selectedIncludesMotion?'файлов':'объектов';
    $: filtered=files.filter(f=>matches(f,filter));
    $: tiles=toTiles(filtered);
    $: scanning=phase==='metadata'||phase==='scanning'||(phase==='done'&&offset<loaded);
    $: allLoaded=phase==='done'&&offset>=loaded;
    $: mayPreview=!!token&&phase!=='cancelled'&&(metadata===true||raw);
    $: viewerFile=viewerId?fileMap.get(viewerId):undefined;
    $: viewerIndex=filtered.findIndex(f=>f.path===viewerId);
    function stopScan(){
        rescanConfirm=false;closeDelete();
        clearTimeout(pollTimer);clearTimeout(thumbTimer);
        const old=token;token='';generation++;closeViewer();
        if(old)void invoke('usb_scan_cancel',{token:old}).catch(()=>{});
    }
    function reset(){
        files=[];fileMap.clear();metaMap.clear();offset=0;loaded=0;metadata=null;selected=new Set();allMode=false;selectMode=false;filter='all';includeLiveVideos=true;
        cache.clear();retries.clear();thumbs={};wanted=[];error='';queuedCount=0;preparedCount=0;importTotal=0;counts=null;collectionCapabilities=null;showScanDetails=false;
    }
    function reconcile(list:string[], visible:boolean, checking:boolean){
        if(disposed||importing)return;
        if(device&&!list.includes(device)){
            stopScan();reset();device='';phase='idle';raw=false;
        }
        if(visible&&!checking&&!device&&list.length===1){device=list[0];void start(false)}
    }
    $: reconcile(devices,active,discovering);
    function chooseDevice(e:Event){device=(e.currentTarget as HTMLSelectElement).value;if(device)void start(false);else{stopScan();reset();phase='idle'}}
    async function start(useRaw:boolean){
        if(!device||disposed||importing)return;
        const chosen=device;stopScan();reset();raw=useRaw;phase='metadata';scanStartedAt=performance.now();const gen=generation;
        try{
            const r=await invoke<{token:string}>('usb_scan_start',{archive,device:chosen,raw:useRaw});
            if(gen!==generation||disposed){void invoke('usb_scan_cancel',{token:r.token}).catch(()=>{});return}
            token=r.token;void poll(gen);
        }catch(e){if(gen===generation){phase='error';error=String(e)}}
    }
    async function poll(gen:number){
        if(disposed||gen!==generation||!token)return;
        let r:Poll;
        try{
            // Polling is read-only with a fixed token and cursor. Retry only
            // transient IPC loss during startup; never restart the scan.
            r=await invoke<Poll>('usb_scan_poll',{token,offset,limit:500});
        }catch(e){
            if(gen!==generation||disposed)return;
            const retry=scanPollRetryDelay(scanStartedAt,performance.now(),String(e));
            if(retry!==null){pollTimer=setTimeout(()=>void poll(gen),retry);return}
            phase='error';error=String(e);return;
        }
        try{
            if(gen!==generation||disposed)return;
            if(r.next_offset<offset||r.next_offset>r.loaded)throw Error('Нарушен порядок чтения медиатеки');
            phase=r.phase;metadata=r.metadata_available;offset=r.next_offset;loaded=r.loaded;counts=r.counts??null;collectionCapabilities=r.collection_capabilities??null;
            if(r.files.length){
                for(const f of r.files)fileMap.set(f.path,f);
                for(const [p,m] of Object.entries(r.media))metaMap.set(p,m);
                files=Array.from(fileMap.values()).sort((a,b)=>(metaMap.get(b.path)?.captured??b.modified/1e9)-(metaMap.get(a.path)?.captured??a.modified/1e9)||a.path.localeCompare(b.path));
                if(allMode)selected=new Set([...selected,...files.filter(f=>matches(f,filter)).map(f=>f.path)]);
            }
            if(r.error)error=r.error;
            else if(phase==='cancelled')error='Сканирование остановлено. Список сохранён; для продолжения пересканируйте iPhone.';
            if((phase==='metadata'||phase==='scanning'||offset<loaded)&&phase!=='cancelled'){
                pollTimer=setTimeout(()=>void poll(gen),r.files.length?150:450);
            }
        }catch(e){if(gen===generation){phase='error';error=String(e)}}
    }
    function setFilter(f:string){filter=f;allMode=false;if(viewerId)closeViewer()}
    function toggle(id:string){if(importing)return;allMode=false;const next=new Set(selected);if(next.has(id))next.delete(id);else next.add(id);selected=next}
    function selectAll(){selectMode=true;selected=new Set([...selected,...filtered.map(f=>f.path)]);allMode=!allLoaded&&scanning}
    function clear(){selected=new Set();allMode=false;selectMode=false}
    let includeLiveVideos=true;
    function expandedSelection(ids:string[],include:boolean){
        const next=new Set(ids);
        if(include)for(const id of ids){const m=metaMap.get(id),mate=m?.companion?fileMap.get(m.companion):undefined;if(m?.primary===true&&mate&&candidateMotion(mate))next.add(mate.path)}
        return [...next];
    }
    $: selectedFiles=files.length?expandedSelection([...selected],includeLiveVideos):[...selected];
    $: fileCount=selectedFiles.length;
    function range(ids:string[]){wanted=ids.slice(0,160);clearTimeout(thumbTimer);if(active)thumbTimer=setTimeout(()=>void pumpThumbs(),50)}
    async function pumpThumbs(){
        if(thumbBusy||disposed||!active||!token||phase==='cancelled'||!(metadata===true||raw))return;
        const gen=generation,chosen=device;
        const now=performance.now();
        const ids=wanted.filter(id=>!cache.has(id)&&(retries.get(id)?.due??0)<=now).slice(0,8);
        if(!ids.length){
            const due=wanted.filter(id=>!cache.has(id)).map(id=>retries.get(id)?.due??now);
            if(due.length){clearTimeout(thumbTimer);thumbTimer=setTimeout(()=>void pumpThumbs(),Math.max(50,Math.min(...due)-now))}
            return;
        }
        thumbBusy=true;
        try{
            const images=await invoke<(string|null)[]>('usb_thumbnails',{device:chosen,token,paths:ids});
            if(disposed||gen!==generation)return;
            for(let i=0;i<ids.length;i++)rememberThumb(ids[i],images[i]??null);
        }catch{if(gen===generation&&!disposed)for(const id of ids)rememberThumb(id,null,true)}
        finally{
            thumbBusy=false;
            if(!disposed&&gen===generation){
                // Keep active viewport items, then oldest items outside it.
                const active=new Set(wanted);
                for(const id of wanted)if(cache.has(id)){const v=cache.get(id)??null;cache.delete(id);cache.set(id,v)}
                while(cache.size>CACHE_LIMIT){const old=Array.from(cache.keys()).find(k=>!active.has(k))??cache.keys().next().value;if(!old)break;cache.delete(old)}
                thumbs=Object.fromEntries(cache);
            }
            if(!disposed&&active){clearTimeout(thumbTimer);thumbTimer=setTimeout(()=>void pumpThumbs(),40)}
        }
    }
    function rememberThumb(id:string,value:string|null,transport=false){
        if(value){cache.set(id,value);retries.delete(id);return}
        const attempts=(retries.get(id)?.attempts??0)+1;
        if(attempts>=(transport?3:2)){cache.set(id,null);retries.delete(id);return}
        retries.set(id,{attempts,due:performance.now()+750*attempts});
        while(retries.size>CACHE_LIMIT){const old=retries.keys().next().value;if(!old)break;retries.delete(old)}
    }
    $: if(active&&mayPreview&&wanted.length){void pumpThumbs()}
    $: if(!active){closeViewer();closeDelete();rescanConfirm=false;clearTimeout(thumbTimer)}
    function brokenThumb(id:string){cache.set(id,null);retries.delete(id);thumbs=Object.fromEntries(cache)}
    function requestId(){return typeof crypto.randomUUID==='function'?crypto.randomUUID():Array.from(crypto.getRandomValues(new Uint8Array(16)),(b,i)=>([4,6,8,10].includes(i)?'-':'')+(i===6?((b&15)|64):i===8?((b&63)|128):b).toString(16).padStart(2,'0')).join('')}
    let viewerCompatTried=false,autoLivePending=false;
    function closeRequest(){const old=viewerRequest;viewerRequest='';previewGeneration++;if(old)void invoke('usb_preview_close',{request:old}).catch(()=>{})}
    function closeViewer(){autoLivePending=false;closeRequest();viewerId='';viewerImage=null;viewerVideo=null;viewerPoster=null;viewerFallback=null;viewerBusy=false;viewerCompanion=null;playingLive=false;viewerMessage='';viewerQuality=''}
    async function getPreview(path:string,preserveStill=false){
        closeRequest();viewerCompatTried=false;
        if(!token||disposed)return;
        const pgen=previewGeneration,gen=generation,request=requestId();viewerRequest=request;
        viewerBusy=true;viewerImage=preserveStill?viewerPoster:null;viewerVideo=null;viewerFallback=null;viewerMessage='';viewerQuality='';
        try{
            const r=await invoke<Preview>('usb_preview_open',{token,device,path,request});
            if(disposed||gen!==generation||pgen!==previewGeneration){void invoke('usb_preview_close',{request}).catch(()=>{});return}
            const normalizedStill=r.kind==='image'&&/\.(heic|heif|avif)$/i.test(path)&&!!r.data;
            viewerImage=r.kind==='image'?(normalizedStill?r.data:r.path?convertFileSrc(r.path):r.data):null;
            viewerVideo=r.kind==='video'&&r.path?convertFileSrc(r.path):null;
            viewerFallback=r.data??null;
            if(!playingLive)viewerCompanion=r.companion&&fileMap.has(r.companion)?r.companion:null;
            viewerQuality=normalizedStill?'Предпросмотр':r.quality==='original'?'Оригинал':r.quality==='compatible'?'Совместимое видео':r.quality==='thumbnail'?'Предпросмотр':'';
            viewerMessage=r.message??(!playingLive&&metaMap.get(viewerId)?.live_photo&&!viewerCompanion?'Видео-компонент Live Photo пока недоступен.':'');
        }catch(e){if(pgen===previewGeneration){viewerMessage='Не удалось открыть файл: '+String(e)}}
        finally{
            if(pgen===previewGeneration){
                viewerBusy=false;
                if(autoLivePending&&path===viewerId){autoLivePending=false;if(autoplayLive&&viewerCompanion&&!playingLive&&gen===generation)void toggleLive()}
            }
        }
    }
    function openViewer(id:string){
        if(!fileMap.has(id)||!mayPreview)return;
        viewerId=id;viewerPoster=thumbs[id]??null;viewerCompanion=null;playingLive=false;autoLivePending=autoplayLive;void getPreview(id);
    }
    function navigate(delta:number){const f=filtered[viewerIndex+delta];if(f)openViewer(f.path)}
    async function toggleLive(){
        if(!viewerId||viewerBusy)return;
        if(playingLive){playingLive=false;autoLivePending=false;viewerVideo=null;viewerImage=viewerPoster;void getPreview(viewerId,true);return}
        if(!viewerCompanion||!token)return;
        const still=viewerId,gen=generation;
        // Retain a checked, in-memory still while the backend independently
        // verifies embedded Apple content identifiers in the two originals.
        const poster=viewerFallback??viewerPoster??thumbs[still]??(viewerImage?.startsWith('data:')?viewerImage:null);
        // Keep the previous still request alive until the backend acquires its
        // validated temporary source; it supersedes that request atomically.
        const oldRequest=viewerRequest;
        previewGeneration++;viewerCompatTried=false;
        const pgen=previewGeneration,request=requestId();viewerRequest=request;
        viewerPoster=poster;viewerImage=poster;viewerVideo=null;viewerBusy=true;
        viewerQuality='Проверяем Live Photo';viewerMessage='Сверяем идентификаторы оригиналов фото и видео.';
        let failure='';
        try{
            const r=await invoke<Preview>('usb_live_preview_open',{token,device,stillPath:still,request});
            if(disposed||gen!==generation||pgen!==previewGeneration){void invoke('usb_preview_close',{request}).catch(()=>{});return}
            if(r.kind==='video'&&r.path){
                playingLive=true;viewerImage=null;viewerVideo=convertFileSrc(r.path);viewerFallback=r.data??null;
                viewerQuality=r.quality==='compatible'?'Проверенная пара · совместимое видео':'Проверенная пара Live Photo';
                viewerMessage=r.message??'';
                return;
            }
            failure=r.message??'Связь оригиналов Live Photo не подтверждена.';
        }catch(e){if(pgen===previewGeneration)failure=String(e)}
        finally{if(oldRequest)void invoke('usb_preview_close',{request:oldRequest}).catch(()=>{});if(pgen===previewGeneration)viewerBusy=false}
        if(!failure||disposed||pgen!==previewGeneration||viewerId!==still)return;
        playingLive=false;viewerQuality='Пара не подтверждена';viewerMessage=failure;
        if(!poster){
            await getPreview(still);
            if(viewerId===still&&generation===gen)viewerMessage=failure;
        }
    }
    async function mediaError(){
        if(viewerVideo&&viewerRequest&&!viewerCompatTried){
            viewerCompatTried=true;viewerVideo=null;viewerBusy=true;
            viewerMessage='Кодек Windows не воспроизвёл оригинал. Готовим совместимое видео.';
            const request=viewerRequest,pgen=previewGeneration;
            try{
                const r=await invoke<Preview>('usb_preview_compatible',{request,forceTranscode:true});
                if(pgen!==previewGeneration||request!==viewerRequest)return;
                if(r.kind==='video'&&r.path&&r.quality==='compatible'){
                    viewerVideo=convertFileSrc(r.path);viewerQuality='Совместимое видео';viewerMessage='Оригинал не изменён.';return;
                }
                if(r.data)viewerFallback=r.data;
            }catch{/* Use still preview below when conversion unavailable. */}
            finally{
            if(pgen===previewGeneration){
                viewerBusy=false;
            }
        }
            if(pgen!==previewGeneration)return;
        }
        viewerVideo=null;const fallback=viewerFallback??viewerPoster;
        viewerImage=viewerImage===fallback?null:fallback;if(!viewerImage)viewerPoster=null;
        viewerFallback=null;viewerQuality=viewerImage?'Предпросмотр':'';
        viewerMessage='Не удалось открыть видео или изображение. Оригинал можно импортировать.';
    }
    function requestRescan(){
        if(!device||importing)return;
        if(selected.size||scanning||files.length){rescanConfirm=true;return}
        void start(false)
    }
    function closeDelete(){deleteDialog=false;deleteTicket++;deleteBusy=false;deleteMessage='';deleteState=''}
    async function checkDelete(){
        if(!device||!selected.size||importing)return;
        deleteDialog=true;deleteBusy=true;deleteMessage='';deleteState='';
        const ticket=++deleteTicket,chosen=device;
        try{
            const r=await invoke<DeleteCapability>('usb_delete_capability',{device:chosen});
            if(ticket!==deleteTicket||chosen!==device)return;
            deleteMessage=r.message;
            deleteState=r.driver_delete===true?'Драйвер сообщил о поддержке удаления':r.driver_delete===false?'Драйвер не сообщил о поддержке удаления':'Возможность удаления не подтверждена';
        }catch(e){if(ticket===deleteTicket){deleteState='Проверка недоступна';deleteMessage=String(e)}}
        finally{if(ticket===deleteTicket)deleteBusy=false}
    }
    function contextActions(id:string){
        return [{id:'open',label:'Открыть'}, {id:'select',label:selected.has(id)?'Снять выбор':'Выбрать'},
            {id:'import',label:filter==='files'?'Импортировать файл':'Импортировать объект',disabled:!archive||phase==='cancelled'}];
    }
    function contextAction({id,action}:{id:string;action:string}){
        if(importing||!active||!fileMap.has(id))return;
        if(action==='open')openViewer(id);
        if(action==='select'){selectMode=true;toggle(id)}
        if(action==='import')void enqueue([id]);
    }
    async function enqueue(only?:string[]){
        if(!(only?.length??selected.size)||importing||!archive||phase==='cancelled'||(!only&&allMode&&scanning))return;
        const chosen=device,gen=generation,paths=expandedSelection(only??[...selected],includeLiveVideos&&(!only||filter!=='files')),request=requestId();
        if(paths.length>100000){error='Выберите не более 100 000 найденных файлов за один импорт.';return}
        importing=true;dispatch('busy',true);queuedCount=0;preparedCount=0;importTotal=paths.length;error='';
        dispatch('preparing',{active:true,total:importTotal,prepared:preparedCount,committed:queuedCount});
        let unlisten:(()=>void)|undefined;
        try{
            // Subscribe before invoking; counts only describe this request.
            // A prepared row is not a queued job until SQLite commits.
            try{unlisten=await listen<EnqueueProgress>('import:enqueue-progress',e=>{
                const p=e.payload;
                if(disposed||gen!==generation||p.request!==request||p.total!==importTotal)return;
                preparedCount=Math.max(preparedCount,Math.min(p.prepared,importTotal));
                if(p.committed&&p.prepared===importTotal)queuedCount=p.prepared;
                dispatch('preparing',{active:true,total:importTotal,prepared:preparedCount,committed:queuedCount});
            })}catch{/* preparation remains indeterminate if the event bus is unavailable */}
            if(disposed||gen!==generation||device!==chosen)throw Error('Устройство изменилось до постановки в очередь.');
            const r=await invoke<{queued:number}>('usb_enqueue',{archive,token,device:chosen,paths,request});
            if(r.queued!==paths.length)throw Error('Ответ очереди не совпадает с выбранными файлами. Проверьте очередь.');
            queuedCount=r.queued;preparedCount=r.queued;
            dispatch('preparing',{active:true,total:importTotal,prepared:preparedCount,committed:queuedCount});
            const next=new Set(selected);paths.forEach(p=>next.delete(p));selected=next;
            if(!only){allMode=false;selectMode=false}dispatch('queued',{queued:queuedCount,total:importTotal});
        }catch(e){
            error=queuedCount===importTotal?'Очередь записана, но подтверждение ответа прервалось. Проверьте раздел «Очередь». '+String(e):
                'Постановка в очередь не подтверждена. Подготовлено '+preparedCount+' из '+importTotal+'; это не означает импорт или сохранение. Проверьте очередь перед повтором. '+String(e);
        }finally{if(unlisten)void Promise.resolve(unlisten()).catch(()=>{});importing=false;dispatch('busy',false);dispatch('preparing',{active:false,total:importTotal,prepared:preparedCount,committed:queuedCount});reconcile(devices,active,discovering)}
    }
    function keydown(e:KeyboardEvent){if(active&&e.key==='Escape'){if(deleteDialog){e.preventDefault();closeDelete()}else if(rescanConfirm){e.preventDefault();rescanConfirm=false}}}
    onDestroy(()=>{disposed=true;stopScan();cache.clear();retries.clear();thumbs={}})
</script>
<svelte:window on:keydown={keydown}/>
<div class="usb-gallery">
    <header class="gallery-head">
        <div class="usb-title"><span class:online={!!device} class="status-dot" title={device?'iPhone подключён по USB':'iPhone не подключён'}></span><h1>Фото с iPhone</h1><span class="usb-count" title={countUnit==="файлов"?"Число медиаобъектов пока неизвестно":"Карточки Apple; Live Photo учитывается один раз"}>{device?(allLoaded?logicalCount.toLocaleString('ru-RU'):'Найдено '+logicalCount.toLocaleString('ru-RU')):''}</span></div>
        <div class="head-controls">
            {#if device && phase!=='needs_raw'}
                <div class="segments" role="group" aria-label="Фильтр медиафайлов">
                    {#each [{id:'all',label:'Все'},{id:'photo',label:'Фото'},{id:'video',label:'Видео'},...(metadata?[{id:'live',label:'Live'},{id:'favorite',label:'Избранное'},{id:'files',label:'Файлы'}]:[])] as f}
                        <button type="button" class:active={filter===f.id} aria-pressed={filter===f.id} on:click={()=>setFilter(f.id)}>{f.label}</button>
                    {/each}
                </div>
            {/if}
            {#if devices.length>1}<select aria-label="Выбрать iPhone" value={device} on:change={chooseDevice} disabled={importing}><option value="">Выберите iPhone</option>{#each devices as id,i}<option value={id}>iPhone {i+1}</option>{/each}</select>{/if}
            {#if !device}<button class="btn" type="button" disabled={importing||discovering} on:click={()=>dispatch('discover')}>⟳ {discovering?'Поиск…':'Повторить поиск'}</button>
            {:else}<button class="btn rescan-button" type="button" disabled={importing} title="Снова прочитать медиатеку iPhone. Ничего не удаляет." aria-label="Пересканировать" on:click={requestRescan}><svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="M20 11a8 8 0 1 0-2.3 5.7"/><path d="M20 5v6h-6"/></svg><span>Пересканировать</span></button>{/if}
            {#if device&&phase!=='needs_raw'}
                <div class="gallery-density"><svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.5" aria-hidden="true"><rect x="4" y="4" width="16" height="16" rx="2"/><path d="M4 12h16M12 4v16"/></svg><input type="range" min="92" max="220" step="16" bind:value={density} aria-label="Размер миниатюр" title="Размер миниатюр"/></div>
                <button type="button" class="select-action" class:active={selectMode} aria-pressed={selectMode} aria-label={selectMode?'Готово':'Выбрать'} title={selectMode?'Готово':'Выбрать'} on:click={()=>selectMode=!selectMode} disabled={importing}><svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" aria-hidden="true"><rect x="4" y="4" width="16" height="16" rx="3"/><path d="m8 12 3 3 5-6"/></svg><span>{selectMode?'Готово':'Выбрать'}</span></button>
            {/if}
        </div>
    </header>
    {#if rescanConfirm}
        <div class="rescan-confirm" role="status"><span>Повторное сканирование заменит текущий список, выбор и позицию прокрутки. Файлы на iPhone и ПК не изменятся.</span><button type="button" class="btn" on:click={()=>rescanConfirm=false}>Отмена</button><button type="button" class="btn primary" on:click={()=>start(false)}>Начать заново</button></div>
    {/if}
    {#if !device}
        <div class="gallery-empty"><div class="empty-icon"><svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.5" aria-hidden="true"><rect x="6" y="2" width="12" height="20" rx="3"/><path d="M10 4h4M10 19h4"/></svg></div><h2>{discovering?'Ищем устройство…':'Подключите iPhone или iPad'}</h2><p>Подключите кабель iPhone или iPad, разблокируйте устройство и нажмите «Доверять», если появится запрос.</p>{#if appleServiceUnavailable}<p>Служба Apple недоступна. Установите или откройте бесплатный Apple Devices, затем подключите iPhone / iPad.</p><button type="button" class="btn primary" disabled={setupBusy} on:click={setupAppleDevices}>{setupBusy?'Проверяем компоненты…':'Установить Apple Devices'}</button><button type="button" class="btn" disabled={setupBusy} on:click={openAppleDevices}>Открыть Microsoft Store</button>{#if storeError}<p>{storeError}</p>{/if}{:else if discoveryError}<FriendlyError message={discoveryError} fallback="Не удалось подключиться к устройству."/>{/if}<button type="button" class="btn" disabled={discovering} on:click={()=>dispatch('discover')}>Проверить подключение</button></div>
    {:else if phase==='needs_raw'}
        <div class="gallery-empty"><div class="empty-icon">!</div><h2>Не удалось открыть медиатеку</h2><p>Можно открыть файлы напрямую, но среди них могут быть скрытые и недавно удалённые снимки.</p><button class="btn primary" on:click={()=>start(true)}>Показать все файлы</button></div>
    {:else}

        {#if scanning||raw||error}
            <div class="gallery-info" class:warn={!!error||raw}>
                {#if scanning}<i class="spin"></i> {phase==='metadata'?'Загружаем альбомы…':'Найдено '+logicalCount.toLocaleString('ru-RU')+' '+countUnit}{/if}
                {#if raw}<span>Все файлы · скрытые и удалённые могут отображаться</span>{/if}
                {#if error}<FriendlyError message={error} fallback="Не удалось прочитать фото с iPhone."/>{/if}
            </div>
        {/if}
        {#if selectMode||selected.size}
            <div class="selection-bar"><strong>{selected.size.toLocaleString('ru-RU')} выбрано <small>{selectionUnit}</small></strong><button type="button" on:click={selectAll} disabled={importing||!filtered.length}>{allLoaded?'Выбрать все':'Выбрать все найденные'}</button><button type="button" on:click={clear} disabled={importing}>Снять выбор</button>{#if metadata&&selected.size}<label title="Видео-кандидаты Live: связь оригиналов проверяется отдельно"><input type="checkbox" bind:checked={includeLiveVideos} disabled={importing}/> Включить видео Live</label>{#if fileCount!==selected.size}<span>{fileCount.toLocaleString('ru-RU')} файлов к импорту</span>{/if}{/if}{#if allMode&&scanning}<span>Новые подходящие файлы тоже выбираются.</span>{/if}
                {#if selected.size}<button type="button" class="btn delete-action" disabled={importing} on:click={checkDelete} title="Проверка возможности удаления без изменения iPhone"><svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="M4 7h16M9 7V4h6v3M6 7l1 13h10l1-13M10 11v5M14 11v5"/></svg>Удалить с iPhone</button>{/if}<button type="button" class="btn primary import-action" disabled={!selected.size||importing||!archive||phase==='cancelled'||(allMode&&scanning)} on:click={()=>enqueue()}>{importing?(queuedCount?'Записано '+queuedCount+' / '+importTotal+' файлов':'Подготовка '+preparedCount+' / '+importTotal+' файлов'):allMode&&scanning?'Ожидаем всю медиатеку…':'Импортировать выбранное'}</button>
            </div>
        {/if}
        {#if importing}
            <div class="enqueue-progress" role="status">
                <progress max={importTotal} value={preparedCount}></progress>
                <span>{queuedCount===importTotal?'Добавлено в очередь':preparedCount===0?'Подготавливаем очередь…':'Подготовлено '+preparedCount.toLocaleString('ru-RU')+' из '+importTotal.toLocaleString('ru-RU')+' файлов'}</span>

            </div>
        {/if}
        {#if tiles.length}
            {#key filter}<VirtualPhotoGrid items={tiles} {thumbs} {selected} {active} selectable selectMode={selectMode} disabled={importing} {density} groupNote={raw?'дата файла':''} on:range={e=>range(e.detail)} on:broken={e=>brokenThumb(e.detail)} {contextActions} on:context={e=>contextAction(e.detail)} on:toggle={e=>toggle(e.detail)} on:open={e=>openViewer(e.detail)}/>{/key}
        {:else if scanning}
            <div class="skeleton-grid" aria-label="Загрузка" role="status">{#each Array(24) as _}<div></div>{/each}</div>
        {:else}
            <div class="gallery-empty"><div class="empty-icon"><svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.7" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><rect x="3" y="4" width="18" height="16" rx="3"/><circle cx="8" cy="9" r="1.5"/><path d="m3 17 6-5 4 4 3-3 5 5"/></svg></div><h2>{phase==='error'?'Сканирование остановилось':'Нет доступных фото и видео'}</h2><p>{phase==='error'?'Можно обновить подключение и повторить сканирование.':'Измените фильтр или убедитесь, что оригиналы находятся на iPhone.'}</p>{#if error}<button class="btn" on:click={()=>start(false)}>Повторить</button>{/if}</div>
        {/if}
        {#if counts&&showScanDetails}
            <section class="scan-details" aria-label="Подробности чтения iPhone">
                <div class="scan-details-top"><strong>Подробности чтения iPhone</strong><button type="button" class="scan-details-close" aria-label="Закрыть подробности" on:click={()=>showScanDetails=false}><svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.7" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="m6 6 12 12M18 6 6 18"/></svg></button></div>
                <dl><div><dt>Доступные файлы камеры</dt><dd>{counts.loaded_resources.toLocaleString('ru-RU')}</dd></div><div><dt>Проверено файлов камеры</dt><dd>{counts.scanned_candidates.toLocaleString('ru-RU')}</dd></div>{#if counts.excluded_or_unknown>0}<div><dt>Без подтверждённого соответствия или исключено</dt><dd>{counts.excluded_or_unknown.toLocaleString('ru-RU')}</dd></div>{/if}<div><dt>Фото / видео (файлы)</dt><dd>{counts.loaded_photos.toLocaleString('ru-RU')} / {counts.loaded_videos.toLocaleString('ru-RU')}</dd></div>
                {#if counts.visible_db_rows!=null}<div><dt>Видимых записей Apple в папках камеры</dt><dd>{counts.visible_db_rows.toLocaleString('ru-RU')}</dd></div><div><dt>Сопоставлено с оригиналами</dt><dd>{(counts.loaded_primary_db_rows??counts.loaded_items).toLocaleString('ru-RU')}</dd></div>
                {#if counts.visible_db_missing!=null}<div><dt>Не сопоставлено с доступными файлами</dt><dd>{counts.visible_db_missing.toLocaleString('ru-RU')}</dd></div>{/if}                {#if counts.visible_db_not_listed!=null}<div><dt>Из них нет в USB-списке папок камеры</dt><dd>{counts.visible_db_not_listed.toLocaleString('ru-RU')}</dd></div>{/if}{#if counts.visible_db_listed_not_importable!=null}<div><dt>Из них в списке есть, но не готовы к импорту</dt><dd>{counts.visible_db_listed_not_importable.toLocaleString('ru-RU')}</dd></div>{/if}
                <div><dt>Скрытые, удалённые или исключённые записи</dt><dd>{(counts.excluded_db_rows??0).toLocaleString('ru-RU')}</dd></div>{#if (counts.non_dcim_visible_rows??0)>0}<div><dt>Видимых записей за пределами папок камеры</dt><dd>{(counts.non_dcim_visible_rows??0).toLocaleString('ru-RU')}</dd></div>{/if}{/if}</dl>
                {#if collectionCapabilities}<dl aria-label="Поддерживаемые данные iPhone"><div><dt>Альбомы</dt><dd>{collectionCapabilities.user_albums?"Доступны":"Не подтверждены"}</dd></div><div><dt>Подтверждённые имена людей</dt><dd>{collectionCapabilities.persons?"Доступны":"Не подтверждены"}</dd></div><div><dt>Координаты и типы медиа</dt><dd>{collectionCapabilities.coordinates&&collectionCapabilities.media_subtypes?"Доступны":collectionCapabilities.coordinates||collectionCapabilities.media_subtypes?"Частично":"Не подтверждены"}</dd></div><div><dt>Порядок коллекций, воспоминания</dt><dd>{collectionCapabilities.album_order&&collectionCapabilities.memories?"Доступны":"Не подтверждены"}</dd></div></dl>{/if}
                <p>Live Photo показывается одной карточкой по записи Apple. Предполагаемые видео-компоненты доступны в фильтре «Файлы»; связь проверяется по идентификаторам оригиналов при просмотре и импорте. Записи Apple не всегда указывают на доступные по USB оригиналы: возможны облачное хранение, другие папки, неподдерживаемый формат или несопоставленные пути. Эти цифры не доказывают потерю данных и не суммируются как количество фотографий.</p>
                {#if (counts.visible_db_missing??0)>0||(counts.non_dcim_visible_rows??0)>0}<p>Чтобы получить максимально полный архив, убедитесь, что оригиналы загружены на iPhone, разблокируйте его и при необходимости повторите сканирование. Проверка не удаляет фотографии.</p>{/if}
            </section>
        {/if}
        <footer class="gallery-footer"><span>{filtered.length.toLocaleString('ru-RU')} {filter==='files'||raw||metadata!==true?'файлов':filter==='all'?'объектов':'в фильтре'}</span><span>{scanning?'Загрузка…':allLoaded?'Список загружен':phase==='error'||phase==='cancelled'?'Частичный список':''}</span>{#if counts}<button class="scan-details-toggle" class:warn={usbCoverageIncomplete(allLoaded,counts)} aria-expanded={showScanDetails} on:click={()=>showScanDetails=!showScanDetails}>{usbCoverageIncomplete(allLoaded,counts)?'Не все записи доступны':'Подробности'} <svg viewBox="0 0 24 24" width="14" height="14" fill="none" stroke="currentColor" stroke-width="1.7" aria-hidden="true"><circle cx="12" cy="12" r="9"/><path d="M12 11v6M12 7h.01"/></svg></button>{/if}</footer>
    {/if}
</div>
{#if active && deleteDialog}
    <div class="capability-backdrop">
        <section class="capability-dialog" role="dialog" aria-modal="true" aria-label="Проверка удаления с iPhone">
            <div class="dialog-top"><h2>Удаление с iPhone</h2><button class="btn" type="button" aria-label="Закрыть" on:click={closeDelete}><svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.7" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="m6 6 12 12M18 6 6 18"/></svg></button></div>
            <p>Выбрано {selected.size.toLocaleString('ru-RU')} файлов. Проверяем, возможно ли удаление. Пока ничего не удаляется.</p>
            {#if deleteBusy}<p role="status"><i class="spin"></i> Проверяем возможности устройства…</p>{:else}<strong>{deleteState}</strong><p>{deleteMessage}</p>{/if}
            <p class="warn">Удаление на iPhone может также удалить фото из iCloud.</p>
            <div class="dialog-actions"><button class="btn primary" type="button" on:click={closeDelete}>Закрыть, сохранить выбор</button></div>
        </section>
    </div>
{/if}
{#if active && viewerFile}
    <PhotoViewer {decoderBootstrap} mediaKey={viewerId} name={viewerFile.name} detail={localDate(day(viewerFile))+' · '+byteLabel(viewerFile.size)} image={viewerImage} video={viewerVideo} poster={viewerPoster} busy={viewerBusy} quality={viewerQuality} message={viewerMessage} live={!!viewerCompanion} liveLabel="Live" {playingLive} canPrevious={viewerIndex>0} canNext={viewerIndex>=0&&viewerIndex<filtered.length-1} nativeMedia={viewerVideo&&viewerRequest?{previewRequest:viewerRequest}:null} selectable selected={selected.has(viewerId)}
        on:close={closeViewer} on:previous={()=>navigate(-1)} on:next={()=>navigate(1)} on:toggle={()=>toggle(viewerId)} on:live={toggleLive} on:mediaerror={mediaError}/>
{/if}
<style>
.usb-gallery{display:flex;flex-direction:column;height:100%;min-height:0;overflow:hidden}
.gallery-head{display:flex;align-items:center;gap:8px;padding:5px 10px;flex:none;min-height:38px;flex-wrap:wrap}
.usb-title{display:flex;align-items:center;gap:6px;min-width:0;white-space:nowrap}.gallery-head h1{font-weight:650;letter-spacing:-.25px;margin:0;font-size:17px;line-height:1.2}.usb-count{font-size:10px;color:var(--text-secondary)}
.status-dot{display:inline-block;width:7px;height:7px;border-radius:50%;flex:none;background:var(--status-neutral)}.status-dot.online{background:var(--status-success)}
.head-controls{display:flex;align-items:center;justify-content:flex-end;gap:5px;margin-left:auto;flex-wrap:wrap}.head-controls select{background:var(--bg-secondary);border:1px solid var(--border);border-radius:6px;color:var(--text-primary);font-size:11px;padding:4px 6px;max-width:100px}
.head-controls .btn,.select-action{display:inline-flex;align-items:center;gap:4px;min-height:27px;padding:4px 7px;border:1px solid var(--border);border-radius:6px;background:transparent;color:var(--text-secondary);font:inherit;font-size:11px;cursor:pointer;white-space:nowrap}.head-controls .btn:hover:not(:disabled),.select-action:hover:not(:disabled){background:var(--bg-grid);color:var(--text-primary)}.select-action.active{background:var(--bg-grid);color:var(--accent)}.select-action:disabled{opacity:.45;cursor:default}.select-action svg,.gallery-density svg{width:16px;height:16px;flex:none}
.segments{display:flex;background:var(--bg-secondary);border:1px solid var(--border);border-radius:7px;padding:2px;gap:1px;flex-shrink:0}
.segments button{color:var(--text-secondary);border:0;background:transparent;font-size:11px;padding:4px 7px;border-radius:5px;cursor:pointer;white-space:nowrap}.segments button.active{background:var(--bg-grid);color:var(--text-primary)}
.gallery-density{display:flex;gap:4px;align-items:center;color:var(--text-secondary)}.gallery-density input{width:60px;accent-color:var(--accent)}
.gallery-info{flex-shrink:0;display:flex;align-items:center;gap:6px;padding:3px 10px;color:var(--info);font-size:11px;flex-wrap:wrap}.warn{color:var(--warning)!important}
.spin{display:inline-block;width:13px;height:13px;border:2px solid var(--border);border-top-color:var(--accent);border-radius:50%;animation:spin .7s linear infinite}@keyframes spin{to{transform:rotate(360deg)}}
.selection-bar{display:flex;align-items:center;gap:10px;flex-wrap:wrap;padding:5px 14px;border-top:1px solid var(--border);border-bottom:1px solid var(--border);font-size:12px;flex-shrink:0;min-height:34px;background:var(--bg-secondary)}
.selection-bar strong{color:var(--text-primary)}.selection-bar>button:not(.btn){color:var(--accent);border:0;background:none;cursor:pointer;padding:4px 0}.selection-bar>span{color:var(--text-secondary);font-size:11px}.selection-bar .import-action{margin-left:auto}
.gallery-empty{flex:1;display:flex;flex-direction:column;align-items:center;justify-content:center;text-align:center;gap:8px;padding:24px;min-height:0;color:var(--text-secondary)}.gallery-empty h2{color:var(--text-primary);margin:0;font-size:23px}.gallery-empty p{font-size:13px;max-width:480px;line-height:1.6;margin:4px 0 10px}.empty-icon{display:grid;place-items:center;width:68px;height:68px;border:1px solid var(--border);border-radius:22px;background:var(--bg-secondary);color:var(--accent);font-size:42px}
.gallery-footer{flex-shrink:0;display:flex;justify-content:space-between;align-items:center;padding:3px 14px;color:var(--text-secondary);font-size:11px;border-top:1px solid var(--border)}
.skeleton-grid{padding:12px;display:grid;grid-template-columns:repeat(auto-fill,minmax(110px,1fr));gap:5px;overflow:hidden}.skeleton-grid>div{aspect-ratio:1;background:linear-gradient(110deg,var(--thumb-b),var(--thumb-a),var(--thumb-b));border-radius:5px;animation:fade 1.2s ease-in-out infinite alternate}@keyframes fade{from{opacity:.5}to{opacity:1}}
@media(prefers-reduced-motion:reduce){.spin,.skeleton-grid>div{animation:none}}
.rescan-button,.delete-action{display:inline-flex;align-items:center;gap:5px}.rescan-button svg,.delete-action svg{width:15px;height:15px}.rescan-button{font-size:12px;color:var(--text-secondary)}.delete-action{color:var(--danger);background:var(--danger-bg)}
.rescan-confirm{display:flex;gap:9px;align-items:center;flex-wrap:wrap;margin:3px 24px;padding:8px 10px;border:1px solid var(--border);border-radius:9px;font-size:12px;color:var(--text-secondary)}.rescan-confirm span{flex:1;min-width:200px}
.capability-backdrop{position:fixed;inset:0;z-index:1250;background:#0009;display:grid;place-items:center;padding:20px}
.capability-dialog{width:min(570px,100%);padding:22px;background:var(--bg-secondary);border:1px solid var(--border);border-radius:16px;box-shadow:0 20px 70px #0008;font-size:13px;line-height:1.6}.capability-dialog h2{margin:0;font-size:22px;letter-spacing:-.4px}.capability-dialog p{color:var(--text-secondary)}.dialog-top,.dialog-actions{display:flex;justify-content:space-between;align-items:center;gap:8px}.dialog-actions{justify-content:flex-end}
@media(max-width:1050px){.head-controls{gap:4px}.segments button{padding:4px 6px}.gallery-density input{width:46px}.rescan-button span,.select-action span{display:none}.head-controls .btn,.select-action{padding:4px 5px}}
.enqueue-progress{display:flex;align-items:center;gap:12px;padding:4px 14px;border-bottom:1px solid var(--border);font-size:12px;color:var(--info);flex-shrink:0;flex-wrap:wrap}.enqueue-progress progress{width:min(200px,100%);accent-color:var(--accent)}.enqueue-progress small{color:var(--text-secondary)}
.scan-details{flex-shrink:0;max-height:220px;overflow:auto;margin:0 14px 4px;padding:10px 12px;border:1px solid var(--border);border-radius:10px;background:var(--bg-secondary);font-size:12px;color:var(--text-secondary)}
.scan-details-top{display:flex;align-items:center;justify-content:space-between;color:var(--text-primary)}.scan-details-close,.scan-details-toggle{background:transparent;color:inherit;border:0;cursor:pointer;display:inline-flex;align-items:center;gap:5px;padding:2px 5px;border-radius:5px}.scan-details-close:hover,.scan-details-toggle:hover{background:var(--bg-grid)}.scan-details-toggle.warn{color:var(--warning)}.scan-details dl{margin:6px 0;display:grid;gap:3px}.scan-details dl div{display:flex;justify-content:space-between;gap:12px}.scan-details dd{margin:0;white-space:nowrap;font-variant-numeric:tabular-nums}.scan-details p{margin:6px 0;line-height:1.4}
.empty-icon svg{width:37px;height:37px}
</style>