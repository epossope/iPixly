<script lang="ts">
    import {readPreference} from "./preferences";
    import FriendlyError from './FriendlyError.svelte';
    import { onMount, onDestroy, createEventDispatcher } from 'svelte';
    import { invoke } from '@tauri-apps/api/core';
    import VirtualPhotoGrid from './VirtualPhotoGrid.svelte';
    import {exactPersonKey,validPersonKeyThumbnail} from './personKeyCover';
    import {collectionThumbnailIdentity,isCurrentThumbnailReply,type ThumbRequestStamp} from './collectionThumbnailIdentity';
    import {thumbnailLane,thumbnailBatchLimit,type ThumbnailLane} from './thumbnailLanes';
    import {archiveDay,embeddedCivilDate,sortArchiveItems,importedDay,recentlyAdded,isRawFile,type PhotoTile} from './photoLayout';

    type Item = {
        asset_id: number; asset_uuid: string; kind: string; favorite: boolean; hidden: boolean;
        taken_at_utc: string | null; date_source?:'apple_capture'|'file_modified'|'icloud_asset_date'|null;tz_offset_minutes?:number|null;embedded_original_local?:string|null;embedded_original_offset_minutes?:number|null;embedded_original_source?:'exif_original'|'quicktime_creation'|null;imported_at?:string|null; live_companion_asset_id?:number|null;live_companion_rel_path?:string|null;live_is_motion?:boolean; resource_kind: string; rel_path: string; abs_path: string; size: number; sha256: string; verified_import?:boolean;available?:boolean;browse_session?:number|null;
    };
    type Album = { id: number; uuid: string; name: string; visible_members: number; unverified_person?:boolean; apple_key_photo_asset_id?:number|null; apple_key_photo_known?:boolean|null; apple_face_crop_revision?:string|null };
    const appleKinds=[{id:'person',title:'Люди'},{id:'place',title:'Места'},{id:'memory',title:'Воспоминания'}] as const;
    function appleKind(album:Album){
        return appleKinds.find(k=>album.uuid.startsWith('apple-collection:'+k.id+':'))?.id??null;
    }
    function missingPersonCover(album:Album){
        if(album.apple_face_crop_revision||album.apple_key_photo_asset_id)return 'Обложка пока недоступна. Проверим при обновлении медиатеки.';
        if(album.apple_key_photo_known===true)return 'Ключевое фото Apple ещё не связано с доступным оригиналом.';
        if(album.apple_key_photo_known===false)return 'Ключевое фото Apple пока не подтверждено.';
        return 'Обложка лица недоступна';
    }
    function appleCollection(album:Album|undefined){return !!album?.uuid.startsWith('apple-collection:')}
    function normalAlbum(album:Album){return !appleCollection(album)}
    export let archivePath: string;
    export let browseRevision=-1;
    export let decoderBootstrap='';
    export let deleteRevision=0;
    export let deleteDisabled=false;
    const dispatch=createEventDispatcher();
    function available(i:Item){return i.available??!!i.abs_path}
    function thumbEntry(i:Item){return {asset_id:i.asset_id,rel_path:i.rel_path,browse_session:i.browse_session??null}}
    export let onOpen: (item: Item,siblings?:Item[]) => void;

    let overview=true,favoriteOnly=false,recentOnly=false,locationOnly=false,dateFilter='',collectionTitle='Все объекты',expandedYear='';
    let pinOrder=['favorite','video','live','photo','recent','raw'];
    function pinKey(){
        let hash=2166136261;for(const ch of archivePath.toLowerCase()){hash^=ch.charCodeAt(0);hash=Math.imul(hash,16777619)}
        return 'ipixly-pins-v1-'+(hash>>>0).toString(16);
    }
    function loadPins(){
        try{const raw=JSON.parse(readPreference(pinKey())??'[]');if(Array.isArray(raw))pinOrder=[...new Set([...raw.filter(x=>pinOrder.includes(x)),...pinOrder])]}catch{}
    }

    let albumCovers:Record<number,string|null>={},pinCovers:Record<string,string|null>={};
    let faceCovers:Record<number,{revision:string;data:string}>={};let faceArchive="";
    let personKeyCovers:Record<number,{token:string;data:string}>={};
    const keyCoverInFlight=new Set<string>();
    let retryKeyCoverAfterReady=false;
    function retainKeyCovers(list:Album[],items:Item[],sameArchive:boolean){
        personKeyCovers=sameArchive?Object.fromEntries(list.flatMap(album=>{
            const current=exactPersonKey(album,items),old=personKeyCovers[album.id];
            return current&&old?.token===current.token?[[album.id,old]]:[];
        })):{};
    }
    // Raw Apple key face derivatives take precedence. The ONLY fallback is
    // a whole thumbnail of the exact Apple-selected key photo, not a crop
    // or first album member. Nothing is inferred about face location.
    async function loadPersonKeyCovers(list:Album[],seq:number){
        const requestedArchive=archivePath;
        const currentRequest=()=>alive&&seq===requestSequence&&overview&&requestedArchive===archivePath;
        if(!currentRequest())return;
        const pending=list.slice(0,2000).flatMap(album=>{
            if(faceCovers[album.id])return [];
            const candidate=exactPersonKey(album,all);
            if(!candidate||personKeyCovers[album.id]?.token===candidate.token)return [];
            const flight=JSON.stringify([requestedArchive,candidate.token]);
            if(keyCoverInFlight.has(flight))return [];
            return [{id:album.id,...candidate,flight}];
        }).slice(0,128);
        for(let offset=0;offset<pending.length;offset+=8){
            if(!currentRequest())return;
            let batch=pending.slice(offset,offset+8).filter(e=>!keyCoverInFlight.has(e.flight));
            const claimed=batch.map(e=>e.flight);
            for(const k of claimed)keyCoverInFlight.add(k);
            try{
                for(let attempt=0;attempt<3&&batch.length;attempt++){
                    if(attempt)await new Promise(resolve=>setTimeout(resolve,attempt===1?750:2500));
                    if(!currentRequest())return;
                    batch=batch.filter(e=>!faceCovers[e.id]&&exactPersonKey(albums.find(a=>a.id===e.id)??{id:0,uuid:'',visible_members:0},all)?.token===e.token);
                    if(!batch.length)break;
                    try{
                        const covers=await invoke<(string|null)[]>('archive_thumbnails',{archivePath:requestedArchive,entries:batch.map(e=>thumbEntry(e.item)),size:256});
                        if(!currentRequest())return;
                        const next:typeof batch=[];
                        for(let i=0;i<batch.length;i++){
                            const e=batch[i],current=albums.find(a=>a.id===e.id);
                            if(!current||faceCovers[e.id]||exactPersonKey(current,all)?.token!==e.token)continue;
                            const data=covers[i];
                            if(validPersonKeyThumbnail(data))personKeyCovers={...personKeyCovers,[e.id]:{token:e.token,data}};
                            else next.push(e);
                        }
                        batch=next;
                    }catch(e){if(!transient(e))break;}
                }
            }finally{
                for(const k of claimed)keyCoverInFlight.delete(k);
                if(retryKeyCoverAfterReady&&!keyCoverInFlight.size){
                    retryKeyCoverAfterReady=false;
                    if(alive&&overview)void loadPersonKeyCovers(albums,requestSequence);
                }
            }
        }
    }
    async function loadPeopleCovers(list:Album[],seq:number){
        const requestedArchive=archivePath;
        await loadFaceCovers(list,seq);
        if(requestedArchive!==archivePath)return;
        await loadPersonKeyCovers(list,seq);
    }
    function failedFaceCover(album:Album,event:Event){
        const current=faceCovers[album.id];
        if(faceArchive!==archivePath||!current||current.revision!==album.apple_face_crop_revision||(event.currentTarget as HTMLImageElement).src!==current.data)return;
        const next={...faceCovers};delete next[album.id];faceCovers=next;
        void loadPersonKeyCovers([album],requestSequence);
    }
    function failedKeyCover(album:Album,event:Event){
        const current=personKeyCovers[album.id];
        if(faceArchive!==archivePath||!current||(event.currentTarget as HTMLImageElement).src!==current.data)return;
        const next={...personKeyCovers};delete next[album.id];personKeyCovers=next;
    }

    async function loadPinCovers(items:Item[],seq:number){
        const candidates=filterAndSort(logical(items),'','all','newest').filter(available);
        const tests:Record<string,(i:Item)=>boolean>={favorite:i=>i.favorite,video:ordinaryVideo,live:isLive,photo:i=>!isVideo(i),recent:i=>recentlyAdded(i),raw:i=>isRawFile(i.rel_path)};
        let pending=Object.entries(tests).flatMap(([id,test])=>{if(pinCovers[id])return [];const item=candidates.find(test);return item?[{id,item}]:[]});
        for(let attempt=0;attempt<3&&pending.length;attempt++){
            if(!alive||seq!==requestSequence||!overview)return;
            if(attempt)await new Promise(resolve=>setTimeout(resolve,attempt===1?750:2500));
            if(!alive||seq!==requestSequence||!overview)return;
            try{
                // Six cards maximum, backend validates each catalog resource and returns only thumbnails.
                const covers=await invoke<(string|null)[]>('archive_thumbnails',{archivePath,entries:pending.map(({item})=>thumbEntry(item)),size:256});
                if(!alive||seq!==requestSequence||!overview)return;
                const next:typeof pending=[];
                pending.forEach((entry,i)=>{if(covers[i])pinCovers={...pinCovers,[entry.id]:covers[i]};else next.push(entry)});
                pending=next;
            }catch(e){if(!transient(e))return}
        }
    }
    async function loadFaceCovers(list:Album[],seq:number){
        const requestedArchive=archivePath;
        const expected=list.filter(a=>a.visible_members>0&&!a.unverified_person&&appleKind(a)==='person'&&/^[0-9a-f]{64}$/.test(a.apple_face_crop_revision??'')&&faceCovers[a.id]?.revision!==a.apple_face_crop_revision);
        for(let offset=0;offset<expected.length;offset+=8){
            if(!alive||seq!==requestSequence||!overview||requestedArchive!==archivePath)return;
            const batch=expected.slice(offset,offset+8);
            try{
                const rows=await invoke<{album_id:number;revision:string;data:string}[]>('list_apple_face_crops',{archivePath:requestedArchive,entries:batch.map(a=>({album_id:a.id,revision:a.apple_face_crop_revision}))});
                if(!alive||seq!==requestSequence||!overview||requestedArchive!==archivePath)return;
                const next={...faceCovers};
                for(const row of rows){
                    const old=batch.find(a=>a.id===row.album_id),current=albums.find(a=>a.id===row.album_id);
                    if(old&&current&&current.uuid===old.uuid&&current.visible_members>0&&!current.unverified_person&&appleKind(current)==='person'&&current.apple_face_crop_revision===row.revision&&row.data.startsWith('data:image/jpeg;base64,')&&row.data.length<=176000)next[row.album_id]={revision:row.revision,data:row.data};
                }
                faceCovers=next;
            }catch{/* A separate exact source-key fallback may be available. */}
        }
    }
    async function loadAlbumCovers(list:Album[],seq:number){
        const visible=list.filter(a=>a.visible_members>0&&!a.unverified_person&&appleKind(a)!=='person');
        // Reserve a cover for each real source grouping and normal albums; at most six total.
        const first=[visible.find(normalAlbum),...appleKinds.map(k=>visible.find(a=>appleKind(a)===k.id))].filter((a):a is Album=>!!a);
        const candidates=[...first,...visible.filter(a=>!first.some(f=>f.id===a.id))].slice(0,6);
        const entries:{id:number;item:Item}[]=[];
        for(const album of candidates){
            if(albumCovers[album.id])continue;
            if(!alive||seq!==requestSequence||!overview)return;
            try{const list=await invoke<Item[]>('list_local_album_items',{archivePath,albumId:album.id});const members=logical(list);const item=members.find(available);if(item)entries.push({id:album.id,item})}catch{}
        }
        // Only the first few visible album covers, no direct original reads.
        let pending=entries;
        for(let attempt=0;attempt<3&&pending.length;attempt++){
            if(!alive||seq!==requestSequence||!overview)return;
            if(attempt)await new Promise(resolve=>setTimeout(resolve,attempt===1?750:2500));
            if(!alive||seq!==requestSequence||!overview)return;
            try{
                const covers=await invoke<(string|null)[]>('archive_thumbnails',{archivePath,entries:pending.map(({item})=>thumbEntry(item)),size:256});
                if(!alive||seq!==requestSequence||!overview)return;
                const next:typeof pending=[];
                pending.forEach((entry,i)=>{const expected=list.find(a=>a.id===entry.id),current=albums.find(a=>a.id===entry.id);if(!expected||!current||current.uuid!==expected.uuid||current.apple_key_photo_asset_id!==expected.apple_key_photo_asset_id||!current.visible_members)return;if(covers[i])albumCovers={...albumCovers,[entry.id]:covers[i]};else next.push(entry)});
                pending=next;
            }catch(e){if(!transient(e))return}
        }
    }
    let albums: Album[] = [];
    type AppleFolder={uuid:string;title:string};
    type AppleHierarchy={album_id:number;source_scope:string;folders:AppleFolder[]};
    type FolderSelection={scope:string;folders:AppleFolder[]};
    let hierarchy:AppleHierarchy[]=[],folderSelection:FolderSelection|null=null;
    function validFolderPath(path:AppleHierarchy){return Number.isSafeInteger(path.album_id)&&path.album_id>0&&/^[a-f0-9]{64}$/.test(path.source_scope)&&Array.isArray(path.folders)&&path.folders.length<=32&&new Set(path.folders.map(f=>f.uuid)).size===path.folders.length&&path.folders.every(f=>/^[a-f0-9]{8}-[a-f0-9]{4}-[a-f0-9]{4}-[a-f0-9]{4}-[a-f0-9]{12}$/i.test(f.uuid)&&typeof f.title==='string'&&f.title.trim().length>0&&f.title.length<=200)}
    function folderPrefix(row:AppleHierarchy,sel:FolderSelection|null){return !sel||(row.source_scope===sel.scope&&sel.folders.every((v,i)=>row.folders[i]?.uuid===v.uuid))}
    function folderView(input:Album[],paths:AppleHierarchy[],sel:FolderSelection|null){
        const byAlbum=new Map(paths.filter(validFolderPath).map(p=>[p.album_id,p]));
        const direct:Album[]=[];const childMap=new Map<string,{key:string;name:string;target:FolderSelection;count:number;sample:number}>();
        for(const album of input){const p=byAlbum.get(album.id);const valid=p&&album.uuid.startsWith('apple-usb:'+p.source_scope+':')?p:null;
            if(!valid){if(!sel)direct.push(album);continue}if(!folderPrefix(valid,sel))continue;
            const depth=sel?.folders.length??0;if(valid.folders.length===depth){direct.push(album);continue}if(valid.folders.length<depth)continue;
            const f=valid.folders[depth],target={scope:valid.source_scope,folders:valid.folders.slice(0,depth+1)};const key=target.scope+':'+target.folders.map(x=>x.uuid).join('/');
            const node=childMap.get(key);if(node)node.count++;else childMap.set(key,{key,name:f.title,target,count:1,sample:album.id});
        }
        return {direct,children:[...childMap.values()].sort((a,b)=>a.name.localeCompare(b.name,'ru')||a.key.localeCompare(b.key))};
    }
    let all: Item[] = [];
    type AppleLocation={asset_id:number;latitude:number;longitude:number};
    let locations:AppleLocation[]=[];
    type AppleMedia={asset_id:number;kind:string};
    const sourceMediaKinds=[{id:'panorama',name:'Панорамы'},{id:'screenshot',name:'Снимки экрана'},{id:'front_camera',name:'Фронтальная камера'},{id:'portrait_depth',name:'Снимки с глубиной'},{id:'slow_motion',name:'Замедленные видео'},{id:'time_lapse',name:'Таймлапсы'},{id:'screen_recording',name:'Записи экрана'},{id:'live_photo',name:'Live Photo'},{id:'raw',name:'RAW'}];
    let sourceMedia:AppleMedia[]=[],sourceMediaFilter='',sourceMediaCovers:Record<string,string|null>={};
    $: mediaByKind=sourceMedia.reduce((map,row)=>{if(Number.isSafeInteger(row.asset_id)&&row.asset_id>0&&sourceMediaKinds.some(k=>k.id===row.kind)){const ids=map.get(row.kind)??new Set<number>();ids.add(row.asset_id);map.set(row.kind,ids)}return map},new Map<string,Set<number>>());
    $: mediaCards=sourceMediaKinds.map(k=>({...k,count:unique.filter(i=>available(i)&&!i.hidden&&mediaByKind.get(k.id)?.has(i.asset_id)).length})).filter(k=>k.count>0);
    async function loadSourceMediaCovers(list:Item[],rows:AppleMedia[],seq:number){
        const chosen=sourceMediaKinds.flatMap(k=>{if(sourceMediaCovers[k.id])return [];const ids=new Set(rows.filter(r=>r.kind===k.id).map(r=>r.asset_id));const item=logical(list).find(i=>available(i)&&!i.hidden&&ids.has(i.asset_id));return item?[{kind:k.id,item}]:[]});
        if(!chosen.length)return;try{const covers=await invoke<(string|null)[]>('archive_thumbnails',{archivePath,entries:chosen.map(v=>thumbEntry(v.item)),size:256});if(alive&&seq===requestSequence&&overview)sourceMediaCovers={...sourceMediaCovers,...Object.fromEntries(chosen.map((v,i)=>[v.kind,covers[i]??null]))};}catch{}
    }
    function validLocation(row:AppleLocation){return Number.isSafeInteger(row.asset_id)&&row.asset_id>0&&Number.isFinite(row.latitude)&&Math.abs(row.latitude)<=90&&Number.isFinite(row.longitude)&&Math.abs(row.longitude)<=180}
    function coordinateLabel(rows:AppleLocation[]|undefined){if(!rows?.length)return "";const text=rows.slice(0,3).map(row=>row.latitude.toFixed(5)+"°, "+row.longitude.toFixed(5)+"°").join(" / ");return rows.length>3?text+" (+"+(rows.length-3)+")":text}
    $: coordinates=locations.filter(validLocation).reduce((map,row)=>{const list=map.get(row.asset_id)??[];if(!list.some(v=>v.latitude===row.latitude&&v.longitude===row.longitude))list.push(row);map.set(row.asset_id,list);return map},new Map<number,AppleLocation[]>());
    $: locationCount=unique.filter(i=>i.asset_id>0&&available(i)&&coordinates.has(i.asset_id)).length;
    let members: Item[] = [];
    let albumId: number | null = null;
    let createName = '',creating=false;
    let renameName = '';
    let renaming = false;
    let confirmDelete = false;
    let mode: 'view' | 'add' | 'remove' | 'delete' = 'view';
    let selected = new Set<number>();
    let query = '';
    let typeFilter = 'all';
    let ordering = 'newest';
    let error = '';
    let notice = '';
    let busy = false;
    let loading = true;
    let limit = 250;
    let requestSequence = 0;
    let alive = true;

    const imageExt = new Set(['jpg','jpeg','png','gif','webp','bmp','avif']);
    const videoExt = new Set(['mp4','mov','m4v','webm','avi']);
    let failed = new Set<string>();

    function ext(path: string): string { return path.match(/\.([a-z0-9]+)$/i)?.[1].toLowerCase() ?? ''; }
    function filename(path: string): string { return path.split(/[\\/]/).pop() ?? path; }
    function safe(item: Item): boolean {
        const parts=item.rel_path.replace(/\\/g,'/').split('/');
        return !item.hidden && parts.length>0 && parts.every(p=>!!p && p!=='.' && p!=='..' && !p.includes(':')) &&
          !['.ifoto','.ipixly','.ifoto-staging','.ipixly-staging','.ifoto-trash','.ipixly-trash'].includes(parts[0].toLowerCase());
    }
    function distinct(items: Item[]): Item[] {
        const map = new Map<number,Item>();
        for (const item of items) {
            if (!safe(item)) continue;
            const old = map.get(item.asset_id);
            if (!old || (item.resource_kind === 'original' && old.resource_kind !== 'original')) map.set(item.asset_id,item);
        }
        return [...map.values()];
    }
    function isLive(item:Item):boolean{return !item.live_is_motion&&(item.kind==='live_photo'||!!(item.live_companion_asset_id!=null&&item.live_companion_rel_path))}
    function isVideo(item: Item): boolean { return item.kind === 'video' || videoExt.has(ext(item.rel_path)); }
    function ordinaryVideo(i:Item){return isVideo(i)&&!i.live_is_motion&&!isLive(i)}
    function month(item: Item): string {
        const date=archiveDay(item).match(/^(\d{4})-(0[1-9]|1[0-2])(?:-|$)/);
        return date ? date[1]+'-'+date[2] : 'unknown';
    }
    function monthTitle(key: string): string {
        if (key==='unknown') return 'Без даты';
        const [y,m]=key.split('-');
        const result=new Intl.DateTimeFormat('ru-RU',{month:'long',year:'numeric',timeZone:'UTC'}).format(new Date(Date.UTC(Number(y),Number(m)-1,1)));
        return result.charAt(0).toUpperCase()+result.slice(1);
    }
    function filterAndSort(items: Item[], q: string, t: string, order: string): Item[] {
        const search=q.trim().toLocaleLowerCase('ru-RU');
        return sortArchiveItems(items.filter(i=>(t==='all'||(t==='video'?ordinaryVideo(i):t==='live'?isLive(i):t==='raw'?isRawFile(i.rel_path):!isVideo(i))) &&
            (!search || (filename(i.rel_path)+' '+(embeddedCivilDate(i)||i.taken_at_utc||'')).toLocaleLowerCase('ru-RU').includes(search))),order==='oldest');
    }
    function group(items: Item[]): {key:string; items:Item[]}[] {
        const grouped=new Map<string,Item[]>();
        for(const item of items){const key=month(item); const values=grouped.get(key)??[]; values.push(item); grouped.set(key,values);}
        return [...grouped].map(([key,items])=>({key,items}));
    }

    $: current = albums.find(a=>a.id===albumId);
    $: ordinaryAlbums=albums.filter(normalAlbum);
    $: folderListing=folderView(ordinaryAlbums,hierarchy,folderSelection);
    $: importedGroups=appleKinds.map(k=>({...k,albums:albums.filter(a=>a.visible_members>0&&appleKind(a)===k.id&&!a.unverified_person)})).filter(k=>k.albums.length>0);
    $: hasUnverifiedPeople=albums.some(a=>a.visible_members>0&&appleKind(a)==='person'&&a.unverified_person);
    $: memberIds = new Set(members.map(i=>i.asset_id));
    $: base = mode==='add' ? distinct(all).filter(i=>i.asset_id>0&&!memberIds.has(i.asset_id)) : albumId===null ? distinct(all) : distinct(members);
    function logical(list:Item[]):Item[]{
        const visible=distinct(list),motion=new Set(visible.filter(i=>i.live_companion_asset_id!=null&&i.live_companion_rel_path).map(i=>i.live_companion_asset_id+':'+i.live_companion_rel_path));
        return visible.filter(i=>!i.live_is_motion||!motion.has(i.asset_id+':'+i.rel_path));
    }
    $: unique=logical(all);
    $: dateGroups=group(filterAndSort(unique,'','all','newest'));
    $: years=Array.from(new Set(dateGroups.filter(g=>g.key!=='unknown').map(g=>g.key.slice(0,4))));
    $: allPins=[
        {id:'favorite',name:'Избранное',icon:'♡',count:unique.filter(i=>i.favorite).length},
        {id:'video',name:'Видео',icon:'▷',count:unique.filter(ordinaryVideo).length},
        {id:'live',name:'Live Photo',icon:'◎',count:unique.filter(isLive).length},
        {id:'photo',name:'Фото',icon:'▧',count:unique.filter(i=>!isVideo(i)).length},
        {id:'recent',name:'Недавние',icon:'◷',count:unique.filter(i=>recentlyAdded(i)).length},
        {id:'raw',name:'RAW',icon:'▣',count:unique.filter(i=>isRawFile(i.rel_path)).length}
    ];
    $: pinned=pinOrder.map(id=>allPins.find(card=>card.id===id)).filter(card=>card&& (card.id!=='raw'||card.count>0)) as typeof allPins;
    $: filtered = filterAndSort((mode==='view'||mode==='delete'?logical(base):base).filter(i=>(!favoriteOnly||i.favorite)&&(!locationOnly||i.asset_id>0&&available(i)&&coordinates.has(i.asset_id))&&(!sourceMediaFilter||i.asset_id>0&&available(i)&&mediaByKind.get(sourceMediaFilter)?.has(i.asset_id))&&(!recentOnly||recentlyAdded(i))&&(!dateFilter||month(i)===dateFilter||month(i).startsWith(dateFilter+'-'))),query,typeFilter,ordering);
    async function openCategory(id:string,title:string){
        await choose(null);overview=false;collectionTitle=title;
        favoriteOnly=id==='favorite';recentOnly=id==='recent';locationOnly=id==='locations';sourceMediaFilter=id.startsWith('apple-media:')?id.slice(12):'';dateFilter=id==='unknown'||/^[0-9]{4}(-[0-9]{2})?$/.test(id)?id:'';
        typeFilter=['photo','video','live','raw'].includes(id)?id:'all';
    }
    function showOverview(){overview=true;void choose(null)}
    let thumbs:Record<string,string|null>={},desired:string[]=[];
    const thumbLaneBusy:Record<ThumbnailLane,boolean>={quick:false,complex:false};
    // Tokens include exact active archive, catalog/browse resource identity
    // and availability. Never retain a failed/old thumbnail under asset_id.
    const thumbCache=new Map<string,string|null>();
    const thumbRetry=new Map<string,{attempts:number;at:number}>();
    const thumbFailedAt=new Map<string,number>();
    const THUMB_REVISIT_MS=30_000;
    let thumbTimer:ReturnType<typeof setTimeout>;
    let thumbGeneration=0,lastDecoderBootstrap=decoderBootstrap;
    $: byId=new Map(filtered.map(i=>[String(i.asset_id),i]));
    $: ordered=recentOnly?[...filtered].sort((a,b)=>(b.imported_at??'').localeCompare(a.imported_at??'')||b.asset_id-a.asset_id):filtered;
    $: tiles=ordered.map(i=>({id:String(i.asset_id),name:filename(i.rel_path)+(locationOnly?" · "+coordinateLabel(coordinates.get(i.asset_id)):""),day:recentOnly?importedDay(i):archiveDay(i),kind:isVideo(i)?'video':'photo',live:isLive(i),favorite:i.favorite,size:i.size,label:available(i)?(locationOnly?coordinateLabel(coordinates.get(i.asset_id)):undefined):'Нет файла',readonly:i.asset_id<0} as PhotoTile));
    $: selectedIds=new Set(Array.from(selected,String));
    function transient(e:unknown){return /заняты|не ответили|не удалось получить миниатюры|timeout|busy|temporar/i.test(String(e))}
    function tokenFor(id:string){const item=byId.get(id);return item?collectionThumbnailIdentity(archivePath,item):null}
    function publishThumbs(){
        const visible:Record<string,string|null>={};
        for(const id of desired){const key=tokenFor(id);if(key!==null&&thumbCache.has(key))visible[id]=thumbCache.get(key)??null;}
        thumbs=visible;
    }
    function clearThumbFailures(){
        for(const [key,data] of thumbCache)if(data===null)thumbCache.delete(key);
        thumbFailedAt.clear();thumbRetry.clear();publishThumbs();
    }
    function thumbFailed(id:string,key:string,mayRetry:boolean){
        if(tokenFor(id)!==key||!desired.includes(id)){thumbRetry.delete(key);return}
        const attempts=(thumbRetry.get(key)?.attempts??0)+1;
        if(mayRetry&&attempts<3){thumbRetry.set(key,{attempts,at:Date.now()+(attempts===1?750:2500)});return}
        thumbRetry.delete(key);thumbCache.set(key,null);thumbFailedAt.set(key,Date.now());
    }
    function schedule(delay=40){
        clearTimeout(thumbTimer);if(!alive||overview||loading)return;
        const pending=desired.flatMap(id=>{const key=tokenFor(id);return key!==null&&!thumbCache.has(key)&&!thumbLaneBusy[thumbnailLane(byId.get(id)?.rel_path)]?[key]:[]});
        if(!pending.length)return;
        const earliest=Math.min(...pending.map(key=>thumbRetry.get(key)?.at??0));
        thumbTimer=setTimeout(()=>void pump(),Math.max(delay,earliest-Date.now()));
    }
    function range(ids:string[]){
        const was=new Set(desired);
        desired=ids.slice(0,160);
        const wanted=new Set<string>();
        for(const id of desired){
            const key=tokenFor(id);if(key===null)continue;wanted.add(key);
            // Bounded retry on a later revisit, not a continuous redraw loop.
            if(!was.has(id)&&thumbCache.get(key)===null&&Date.now()-(thumbFailedAt.get(key)??Date.now())>=THUMB_REVISIT_MS){
                thumbCache.delete(key);thumbFailedAt.delete(key);
            }
        }
        for(const key of thumbRetry.keys())if(!wanted.has(key))thumbRetry.delete(key);
        publishThumbs();schedule(70);
    }
    function syncThumbIdentity(_items:Map<string,Item>,_archive:string){publishThumbs();schedule()}
    $: syncThumbIdentity(byId,archivePath);
    function pump(){
        if(!alive||overview||loading)return;
        const now=Date.now();
        for(const lane of ['quick','complex'] as const){
            if(thumbLaneBusy[lane])continue;
            const ready=desired.filter(id=>{const key=tokenFor(id);return key!==null&&!thumbCache.has(key)&&(thumbRetry.get(key)?.at??0)<=now&&thumbnailLane(byId.get(id)?.rel_path)===lane});
            if(ready.length)void loadBatch(lane,ready.slice(0,thumbnailBatchLimit(lane,thumbRetry.has(tokenFor(ready[0])!))));
        }
        schedule();
    }
    async function loadBatch(lane:ThumbnailLane,batch:string[]){
        const requestedArchive=archivePath,sequence=requestSequence,generation=thumbGeneration;
        const valid=batch.flatMap(id=>{
            const item=byId.get(id),key=tokenFor(id);if(!item||key===null)return [];
            if(!available(item)){thumbFailed(id,key,false);return []}
            return [{id,item,stamp:{archive:requestedArchive,sequence,generation,token:key} as ThumbRequestStamp}];
        });
        const current=(v:typeof valid[number])=>alive&&!overview&&isCurrentThumbnailReply(v.stamp,{
            archive:archivePath,sequence:requestSequence,generation:thumbGeneration,token:tokenFor(v.id)??''
        });
        thumbLaneBusy[lane]=true;
        try{
            if(valid.length){
                const r=await invoke<(string|null)[]>('archive_thumbnails',{archivePath:requestedArchive,entries:valid.map(v=>thumbEntry(v.item)),size:256});
                valid.forEach((v,i)=>{if(!current(v))return;const key=v.stamp.token;if(r[i]){thumbRetry.delete(key);thumbFailedAt.delete(key);thumbCache.set(key,r[i])}else thumbFailed(v.id,key,true)});
            }
        }catch(e){valid.forEach(v=>{if(current(v))thumbFailed(v.id,v.stamp.token,transient(e))})}
        finally{
            thumbLaneBusy[lane]=false;if(alive&&!overview){
                const needed=new Set(desired.map(tokenFor).filter((v):v is string=>v!==null));
                while(thumbCache.size>192){const old=[...thumbCache.keys()].find(k=>!needed.has(k));if(!old)break;thumbCache.delete(old);thumbFailedAt.delete(old);thumbRetry.delete(old)}
                publishThumbs();schedule();
            }
        }
    }
    function brokenThumb({id,src}:{id:string;src:string}){
        const key=tokenFor(id);if(key===null||thumbCache.get(key)!==src)return;
        thumbFailed(id,key,false);publishThumbs();
    }
    function recoverAfterDecoder(){
        thumbGeneration++;clearThumbFailures();schedule();
        if(!alive||loading||!overview)return;
        if(keyCoverInFlight.size)retryKeyCoverAfterReady=true;
        void loadPeopleCovers(albums,requestSequence);
        void loadAlbumCovers(albums,requestSequence);
        void loadPinCovers(all,requestSequence);
        void loadSourceMediaCovers(all,sourceMedia,requestSequence);
    }
    $: if(decoderBootstrap!==lastDecoderBootstrap){
        lastDecoderBootstrap=decoderBootstrap;
        if(decoderBootstrap==='ready')recoverAfterDecoder();
    }
    function deleteSelected(id?:string){if(deleteDisabled||busy||loading)return;const ids=id&&!selected.has(Number(id))?[Number(id)]:[...selected];const chosen=ids.map(k=>byId.get(String(k))).filter(Boolean);if(chosen.length)dispatch('delete',chosen)}
    function contextActions(id:string){if(mode==='add'||mode==='remove')return [];return [{id:'open',label:'Открыть'},{id:'select',label:selected.has(Number(id))?'Снять выбор':'Выбрать'},{id:'delete',label:'Удалить',disabled:deleteDisabled}]}
    function contextAction({id,action}:{id:string;action:string}){const i=byId.get(id);if(!i)return;if(action==='delete')deleteSelected(id);else if(action==='select'){mode='delete';toggle(i)}else if(action==='open'&&available(i))onOpen(i,ordered)}
    function selectTile(id:string){const item=byId.get(id);if(item)toggle(item)}
    function favoriteTile(id:string){const item=byId.get(id);if(item&&item.asset_id>0)void mutate(()=>invoke('favorite',{assetId:item.asset_id,favorite:!item.favorite}),'Избранное обновлено.')}

    function friendly(e: unknown): string {
        const m=String(e);
        if(m.includes('UNIQUE constraint failed: albums.name')) return 'Альбом с таким названием уже существует.';
        return m;
    }
    async function reload(id=albumId): Promise<void> {
        const seq=++requestSequence;
        loading=true;clearThumbFailures();
        error='';
        try {
            const requestedArchive=archivePath;
            const [a,items,points,subtypes,folders] = await Promise.all([
                invoke<Album[]>('list_local_albums',{archivePath}),
                invoke<Item[]>('list_local_collection_items',{archivePath}),
                invoke<AppleLocation[]>('list_apple_locations',{archivePath}).catch(()=>[]),
                invoke<AppleMedia[]>('list_apple_media_subtypes',{archivePath}).catch(()=>[]),
                invoke<AppleHierarchy[]>('list_apple_album_hierarchy',{archivePath}).catch(()=>[])
            ]);
            const valid=id!==null && a.some(v=>v.id===id) ? id : null;
            const albumItems = valid===null ? [] : await invoke<Item[]>('list_local_album_items',{archivePath,albumId:valid});
            if(!alive || seq!==requestSequence || archivePath!==requestedArchive) return;
            locations=Array.isArray(points)?points:[];
            sourceMedia=Array.isArray(subtypes)?subtypes:[];sourceMediaCovers={};
            hierarchy=Array.isArray(folders)?folders:[];if(folderSelection&&!hierarchy.some(p=>validFolderPath(p)&&folderPrefix(p,folderSelection)))folderSelection=null;
            retainKeyCovers(a,items,faceArchive===requestedArchive);const prior=new Map(albums.map(v=>[v.id,v]));faceCovers=faceArchive===requestedArchive?Object.fromEntries(a.filter(v=>v.visible_members>0&&!v.unverified_person&&prior.get(v.id)?.uuid===v.uuid&&!!faceCovers[v.id]&&faceCovers[v.id].revision===v.apple_face_crop_revision).map(v=>[v.id,faceCovers[v.id]])):{};faceArchive=requestedArchive;
            albums=a; all=items; members=albumItems; albumId=valid;albumCovers={};pinCovers={};if(valid===null&&overview){void loadPeopleCovers(a,seq);void loadAlbumCovers(a,seq);void loadPinCovers(items,seq);void loadSourceMediaCovers(items,sourceMedia,seq)}
            failed=new Set();
        } catch(e) { if(alive&&seq===requestSequence) error=friendly(e); }
        finally { if(alive&&seq===requestSequence){loading=false;publishThumbs();schedule();} }
    }
    async function choose(id:number|null): Promise<void> {
        if(busy) return;
        mode='view'; selected=new Set(); confirmDelete=false; renaming=false; notice=''; query=''; limit=250;favoriteOnly=false;recentOnly=false;locationOnly=false;sourceMediaFilter='';dateFilter='';typeFilter='all';if(id!==null){overview=false;collectionTitle='Альбом'}
        albumId=id; members=[];
        await reload(id);
    }
    async function mutate(action:()=>Promise<unknown>, message:string, next?:number|null): Promise<void> {
        if(busy) return;
        busy=true; error=''; notice='';
        try {
            const result=await action();
            if (!alive) return;
            const nextId = typeof next === 'undefined' ? (typeof result==='number'&&message==='Альбом создан.'?result:albumId) : next;
            mode='view'; selected=new Set(); confirmDelete=false; renaming=false;
            if(nextId!==null)overview=false;else if(message==='Альбом удалён. Оригиналы сохранены.')overview=true;notice=message;
            await reload(nextId);
        } catch(e){ if(alive) error=friendly(e); }
        finally{ if(alive) busy=false; }
    }
    async function create(): Promise<void> {
        const name=createName.trim(); if(!name) return;
        await mutate(async()=>{const id=await invoke<number>('create_local_album',{archivePath,name});createName='';creating=false;return id;},'Альбом создан.');
    }
    async function rename(): Promise<void> {
        if(albumId===null||appleCollection(current)||!renameName.trim()) return;
        const id=albumId;
        await mutate(()=>invoke('rename_local_album',{archivePath,albumId:id,name:renameName.trim()}),'Название сохранено.');
    }
    async function removeAlbum(): Promise<void> {
        if(albumId===null||appleCollection(current)||!confirmDelete)return;
        const id=albumId;
        await mutate(()=>invoke('delete_local_album',{archivePath,albumId:id}),'Альбом удалён. Оригиналы сохранены.',null);
    }
    function toggle(item:Item):void{
        if(mode==='view'){if(!available(item)){error='Файл отсутствует или путь небезопасен. Проверьте архив.';return;}onOpen(item,ordered);return;}
        if(item.asset_id<0&&mode!=='delete')return;const copy=new Set(selected);
        if(copy.has(item.asset_id)) copy.delete(item.asset_id);
        else if(copy.size<5000) copy.add(item.asset_id);
        else {error='За один раз можно выбрать не более 5000 элементов.';return;}
        selected=copy;
    }
    async function saveSelection(): Promise<void> {
        if(albumId===null||appleCollection(current)||selected.size===0||mode==='view'||mode==='delete')return;
        const id=albumId,ids=[...selected];
        const command=mode==='add'?'add_local_album_assets':'remove_local_album_assets';
        await mutate(()=>invoke(command,{archivePath,albumId:id,assetIds:ids}),
            mode==='add'?'Добавлено в альбом.':'Убрано из альбома. Оригиналы сохранены.');
    }
    function startMode(m:'add'|'remove'):void {if(appleCollection(current))return;mode=m;selected=new Set();query='';limit=250;notice='';confirmDelete=false;renaming=false;}
    let seenDeleteRevision=deleteRevision;
    $: if(deleteRevision!==seenDeleteRevision){seenDeleteRevision=deleteRevision;mode='view';selected=new Set();void reload(albumId)}
    let lastBrowseRevision=-1,refreshingBrowse=false;
    async function refreshBrowse(revision:number){
        if(refreshingBrowse||loading||busy||!alive||lastBrowseRevision===revision)return;
        lastBrowseRevision=revision;refreshingBrowse=true;
        const seq=requestSequence,requested=archivePath,currentAlbum=albumId;
        try{
            const [next,nextAlbums,points,subtypes,folders,nextMembers]=await Promise.all([
                invoke<Item[]>('list_local_collection_items',{archivePath}),
                invoke<Album[]>('list_local_albums',{archivePath}),
                invoke<AppleLocation[]>('list_apple_locations',{archivePath}).catch(()=>locations),
                invoke<AppleMedia[]>('list_apple_media_subtypes',{archivePath}).catch(()=>sourceMedia),
                invoke<AppleHierarchy[]>('list_apple_album_hierarchy',{archivePath}).catch(()=>hierarchy),
                currentAlbum===null?Promise.resolve([]):invoke<Item[]>('list_local_album_items',{archivePath,albumId:currentAlbum})
            ]);
            if(!alive||seq!==requestSequence||requested!==archivePath||albumId!==currentAlbum)return;
            // Keep existing covers for unchanged albums; a changed exact Apple key
            // can never keep displaying the old key image as if it were current.
            const old=new Map(albums.map(a=>[a.id,a]));
            albumCovers=Object.fromEntries(nextAlbums.filter(a=>a.visible_members>0&&old.get(a.id)?.uuid===a.uuid&&old.get(a.id)?.apple_key_photo_asset_id===a.apple_key_photo_asset_id&&!!albumCovers[a.id]).map(a=>[a.id,albumCovers[a.id]]));
            retainKeyCovers(nextAlbums,next,faceArchive===requested);
            faceCovers=Object.fromEntries(nextAlbums.filter(a=>a.visible_members>0&&!a.unverified_person&&old.get(a.id)?.uuid===a.uuid&&!!faceCovers[a.id]&&faceCovers[a.id].revision===a.apple_face_crop_revision).map(a=>[a.id,faceCovers[a.id]]));
            albums=nextAlbums;all=next;locations=points;sourceMedia=subtypes;hierarchy=folders;
            if(currentAlbum!==null)members=nextMembers;
            if(overview){void loadPeopleCovers(nextAlbums,seq);void loadAlbumCovers(nextAlbums,seq);void loadPinCovers(next,seq);void loadSourceMediaCovers(next,subtypes,seq)}
        }catch{}finally{refreshingBrowse=false}
    }
    $: if(!loading&&!busy&&!refreshingBrowse&&browseRevision!==lastBrowseRevision)void refreshBrowse(browseRevision);
    onMount(()=>{lastBrowseRevision=browseRevision;loadPins();void reload(null);});
    onDestroy(()=>{alive=false;requestSequence++;clearTimeout(thumbTimer);thumbCache.clear();thumbRetry.clear();thumbFailedAt.clear()});
</script>

<div class="collections" class:detail-mode={!overview}>
    {#if overview}
        <div class="overview-head collections-top"><h2>Коллекции</h2><button class="icon-button" aria-label="Обновить коллекции" title="Обновить" on:click={()=>reload(null)} disabled={busy||loading}><svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.7" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="M20 5v5h-5M20 10a8 8 0 1 0 .1 4"/></svg></button></div>
        {#if error}<FriendlyError message={error} fallback="Не удалось открыть коллекцию."/>{/if}
        {#if loading}<p class="empty">Загрузка коллекций…</p>{:else}

            <div class="pinned-grid">{#each pinned as card(card.id)}
                <div class="pin-wrapper">
                    <button class="collection-card" aria-label={card.name+" · "+card.count} title={card.id==="raw"?"RAW — исходные файлы камеры без обработки · "+card.count:card.count+" объектов"} on:click={()=>openCategory(card.id,card.name)}><span class="pin-art" aria-hidden="true">{#if pinCovers[card.id]}<img src={pinCovers[card.id]??''} alt="" loading="lazy" on:error={()=>pinCovers={...pinCovers,[card.id]:null}}/>{:else}<span class="collection-icon">{card.icon}</span>{/if}</span><strong>{card.name}</strong></button>

                </div>
            {/each}</div>
            <div class="overview-head section-heading"><h3>{folderSelection?.folders.at(-1)?.title??"Мои альбомы"}</h3>
            {#if !folderSelection}<div class="create-actions">
                {#if creating}<form on:submit|preventDefault={create} class="create-form"><input bind:value={createName} maxlength="100" aria-label="Название альбома" placeholder="Название" disabled={busy}/><button class="icon-button accent" type="submit" title="Создать альбом" aria-label="Создать альбом" disabled={busy||!createName.trim()}>✓</button></form>{/if}
                <button class="icon-button" aria-label={creating?"Отменить создание":"Новый альбом"} title={creating?"Отменить":"Новый альбом"} on:click={()=>{creating=!creating;if(!creating)createName=''}}>{creating?"×":"+"}</button>
            </div>{/if}
        </div>
            {#if folderSelection}<div class="album-note"><button class="btn" on:click={()=>folderSelection=folderSelection&&folderSelection.folders.length>1?{scope:folderSelection.scope,folders:folderSelection.folders.slice(0,-1)}:null}>‹ Назад по папкам</button> С iPhone · {folderSelection.folders.map(f=>f.title).join(' / ')}</div>{/if}
            {#if folderListing.direct.length||folderListing.children.length}<div class="album-grid">{#each folderListing.children as folder(folder.key)}<button class="album-card" aria-label={'Папка '+folder.name+' · '+folder.count+' альбомов'} title="Вложенная папка iPhone" on:click={()=>folderSelection=folder.target}><div class="album-art" aria-hidden="true">{#if albumCovers[folder.sample]}<img src={albumCovers[folder.sample]??''} loading="lazy" alt=""/>{:else}<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.6" aria-hidden="true"><path d="M3 7a2 2 0 0 1 2-2h5l2 2h7a2 2 0 0 1 2 2v10H3z"/></svg>{/if}</div><strong>{folder.name}</strong><small class="album-origin">Папка · {folder.count} альбомов</small></button>{/each}{#each folderListing.direct as album(album.uuid)}<button class="album-card" aria-label={album.name+" · "+album.visible_members} title={album.visible_members+" объектов"} on:click={()=>choose(album.id)}><div class="album-art" aria-hidden="true">{#if albumCovers[album.id]}<img src={albumCovers[album.id]??''} alt="" loading="lazy" on:error={()=>albumCovers={...albumCovers,[album.id]:null}}/>{:else}<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.5"><rect x="4" y="5" width="16" height="14" rx="2"/><path d="M7 2h10M2 9v8M7 15l3-3 3 3 3-2 3 3"/></svg>{/if}</div><strong>{album.name}</strong>{#if album.uuid.startsWith("apple-usb:")}<small class="album-origin">С iPhone</small>{/if}</button>{/each}</div>
            {:else}<p class="album-empty">Альбомов пока нет</p>{/if}
            {#each importedGroups as group (group.id)}
                <h3 class="section-heading source-group-heading">{group.title}<small>С iPhone</small></h3>
                <div class="album-grid source-group">{#each group.albums as album(album.uuid)}
                    <button class="album-card" class:person-card={group.id==='person'} aria-label={group.id==='person'?"Люди · "+album.visible_members:album.name+" · "+album.visible_members} title={group.id==='person'?(faceCovers[album.id]?"Лицо, выбранное на iPhone":personKeyCovers[album.id]?"Ключевое фото iPhone (лицо не выделено)":missingPersonCover(album)):album.visible_members+" объектов, получено с iPhone"} on:click={()=>choose(album.id)}>
                        <div class="album-art" class:person-art={group.id==='person'} aria-hidden="true">{#if group.id==='person'&&faceCovers[album.id]}<img src={faceCovers[album.id].data} alt="" loading="lazy" on:error={(event)=>failedFaceCover(album,event)}/>{:else if group.id==='person'&&personKeyCovers[album.id]}<img class="person-key-photo" src={personKeyCovers[album.id].data} loading="lazy" alt="" on:error={(event)=>failedKeyCover(album,event)}/>{:else if group.id!=='person'&&albumCovers[album.id]}<img src={albumCovers[album.id]??''} alt="" loading="lazy" on:error={()=>albumCovers={...albumCovers,[album.id]:null}}/>{:else}
                            {#if group.id==='person'}<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.6"><circle cx="12" cy="8" r="3"/><path d="M5 20v-2c0-3 3-5 7-5s7 2 7 5v2"/></svg>
                            {:else if group.id==='place'}<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.6"><path d="M19 10c0 5-7 10-7 10S5 15 5 10a7 7 0 1 1 14 0Z"/><circle cx="12" cy="10" r="2.2"/></svg>
                            {:else}<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.6"><rect x="3" y="5" width="18" height="14" rx="2"/><path d="m10 9 5 3-5 3Z"/></svg>{/if}
                        {/if}</div>
                        {#if group.id!=='person'}<strong>{album.name}</strong>{/if}
                    </button>
                {/each}</div>
            {/each}
            {#if hasUnverifiedPeople}
                {#if !importedGroups.some(group=>group.id==='person')}<h3 class="section-heading source-group-heading">Люди <small>С iPhone</small></h3>{/if}
                <p class="album-empty people-partial">Перенос раздела «Люди» пока неполный.</p>
            {/if}
            {#if locationCount>0}
                <h3 class="section-heading source-group-heading">Места </h3>
                <div class="album-grid source-group">
                    <button class="album-card" aria-label={"Фото с координатами iPhone · "+locationCount} title="Координаты сохранённых фото, без определения названий мест" on:click={()=>openCategory('locations','Места · координаты iPhone')}>
                        <div class="album-art" aria-hidden="true"><svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.6"><path d="M19 10c0 5-7 10-7 10S5 15 5 10a7 7 0 1 1 14 0Z"/><circle cx="12" cy="10" r="2.2"/></svg></div><strong>Фото с геометками</strong><small class="album-origin">{locationCount} объектов</small>
                    </button>
                </div>
            {/if}
            {#if mediaCards.length}
                <h3 class="section-heading source-group-heading">Типы медиа <small>С iPhone</small></h3>
                <div class="album-grid source-group">{#each mediaCards as card(card.id)}<button class="album-card" title={card.name+' — тип из метаданных iPhone'} aria-label={card.name+' · '+card.count+' объектов с iPhone'} on:click={()=>openCategory('apple-media:'+card.id,card.name)}><div class="album-art" aria-hidden="true">{#if sourceMediaCovers[card.id]}<img src={sourceMediaCovers[card.id]??''} alt="" loading="lazy"/>{:else}<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.6" aria-hidden="true"><rect x="3" y="4" width="18" height="16" rx="3"/><path d="m3 17 6-5 4 4 3-3 5 5"/><circle cx="8" cy="9" r="1.4"/></svg>{/if}</div><strong>{card.name}</strong><small class="album-origin">{card.count} объектов</small></button>{/each}</div>
            {/if}

            <h3 class="section-heading">По годам</h3>
            <div class="date-grid year-grid">{#each years as year}<button class="date-card" class:year-open={expandedYear===year} aria-expanded={expandedYear===year} on:click={()=>expandedYear=expandedYear===year?'':year}><strong>{year}</strong><span>{expandedYear===year?'⌄':'›'}</span></button>{/each}
            {#if dateGroups.some(g=>g.key==='unknown')}<button class="date-card" on:click={()=>openCategory('unknown','Без даты')}><strong>Без даты</strong><span>›</span></button>{/if}</div>
            {#if expandedYear}
                <div class="overview-head section-heading"><h3>{expandedYear} · месяцы</h3><button class="year-all" type="button" on:click={()=>openCategory(expandedYear,expandedYear)}>Весь год</button></div>
                <div class="date-grid year-months">{#each dateGroups.filter(g=>g.key.startsWith(expandedYear+'-')) as g(g.key)}<button class="date-card" on:click={()=>openCategory(g.key,monthTitle(g.key))}><strong>{monthTitle(g.key).replace(/\s+\d{4}.*$/,'')}</strong><span>›</span></button>{/each}</div>
            {/if}
        {/if}
    {:else}
    <div class="detail-head">
        <button type="button" class="icon-button back-link" aria-label="Назад к коллекциям" title="Назад" on:click={showOverview} disabled={busy}><svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="m14 6-6 6 6 6"/></svg></button>
        <div class="detail-title"><h2>{current&&appleKind(current)==='person'?"Люди":current?.name??collectionTitle}</h2>{#if mode!=='view'}<small>{selected.size} выбрано</small>{:else if appleCollection(current)}<small>С iPhone</small>{/if}</div>
        {#if albumId!==null&&current&&!appleCollection(current)}
            <div class="actions">
            {#if mode==='view' && !renaming && !confirmDelete}
                <button class="icon-button accent" aria-label="Добавить снимки" title="Добавить снимки" on:click={()=>startMode('add')} disabled={busy||loading}><svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.7" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="M12 5v14M5 12h14"/></svg></button>
                <button class="icon-button" aria-label="Убрать из альбома" title="Убрать из альбома" on:click={()=>startMode('remove')} disabled={busy||loading||!members.length}><svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.7" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="M5 12h14"/></svg></button>
                <button class="icon-button" aria-label="Переименовать" title="Переименовать" on:click={()=>{renaming=true;renameName=current?.name??'';}} disabled={busy||loading}><svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.7" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="m5 16 11-11 3 3L8 19H5zM14 7l3 3"/></svg></button>
                <button class="icon-button" aria-label="Удалить альбом" title="Удалить альбом" on:click={()=>{confirmDelete=true;}} disabled={busy||loading}><svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" aria-hidden="true"><path d="M4 7h16M9 7V4h6v3M6 7l1 13h10l1-13M10 11v5M14 11v5"/></svg></button>
            {:else if mode==='add'||mode==='remove'}
                <button class="accent compact-action" on:click={saveSelection} disabled={busy||loading||!selected.size}>{mode==='add'?'Добавить':'Убрать'}</button>
                <button class="icon-button" title="Отмена" aria-label="Отмена выбора" on:click={()=>{mode='view';selected=new Set();}} disabled={busy}><svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.7" stroke-linecap="round" aria-hidden="true"><path d="m6 6 12 12M18 6 6 18"/></svg></button>
            {/if}
            </div>
        {/if}
        {#if mode==='delete'}<button class="icon-button" aria-label="Удалить выбранное" title="В корзину iPixly" disabled={deleteDisabled||busy||loading||!selected.size} on:click={()=>deleteSelected()}><svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.7" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="M4 7h16M9 7V4h6v3M6 7l1 13h10l1-13M10 11v5M14 11v5"/></svg></button><button class="icon-button" aria-label="Снять выбор" on:click={()=>{mode='view';selected=new Set()}}><svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.7" stroke-linecap="round" aria-hidden="true"><path d="m6 6 12 12M18 6 6 18"/></svg></button>{:else if mode==='view'}<button class="icon-button" aria-label="Выбрать фото и видео" title="Выбрать" disabled={busy||loading} on:click={()=>{mode='delete';selected=new Set()}}><svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.7" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><rect x="4" y="4" width="16" height="16" rx="3"/><path d="m8 12 3 3 5-6"/></svg></button>{/if}
        <div class="filters">
            <input type="search" bind:value={query} placeholder="Поиск" aria-label="Фильтр по имени или дате"/>
            <select bind:value={typeFilter} aria-label="Тип медиа">
                <option value="all">Все</option><option value="photo">Фото</option><option value="video">Видео</option><option value="live">Live</option>{#if base.some(i=>isRawFile(i.rel_path))}<option value="raw">RAW</option>{/if}
            </select>
            <select bind:value={ordering} aria-label="Порядок по дате">
                <option value="newest">Новые</option><option value="oldest">Старые</option>
            </select>
        </div>
        <button class="icon-button" aria-label="Обновить" title="Обновить" on:click={()=>reload()} disabled={busy||loading}><svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.7" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="M20 5v5h-5M20 10a8 8 0 1 0 .1 4"/></svg></button>
    </div>
    {#if recentOnly}<span class="sr-only recent-description">последние 30 дней</span>{/if}
    {#if current&&(current.uuid.startsWith("apple-usb:")||appleCollection(current))}<p class="album-note">С iPhone · сортировка на ПК</p>{/if}
    {#if sourceMediaFilter}<p class="album-note">С iPhone · сортировка на ПК</p>{/if}
    {#if locationOnly}<p class="album-note">Фото с геометками · без названий мест</p>{/if}

    {#if error}<FriendlyError message={error} fallback="Не удалось открыть коллекцию."/>{/if}
    {#if notice}<p class="success" role="status">{notice}</p>{/if}
    {#if renaming}
        <form class="actions confirm" on:submit|preventDefault={rename}>
            <input bind:value={renameName} maxlength="100" aria-label="Новое название альбома" disabled={busy}/>
            <button type="submit" class="accent" disabled={busy||!renameName.trim()}>Сохранить</button>
            <button type="button" on:click={()=>renaming=false} disabled={busy}>Отмена</button>
        </form>
    {/if}
    {#if confirmDelete}
        <div class="confirm">
            <p>Удалить альбом «{current?.name}»? Фото и видео останутся в медиатеке.</p>
            <button on:click={removeAlbum} disabled={busy}>Удалить альбом</button>
            <button on:click={()=>confirmDelete=false} disabled={busy}>Отмена</button>
        </div>
    {/if}
    {#if loading}<p class="empty">Загрузка коллекций…</p>
    {:else if filtered.length===0}
        <p class="empty">{mode==='add'?'Нет доступных снимков для добавления.':albumId!==null?'Нет подходящих снимков.':'Нет подходящих снимков.'}</p>
    {:else}
        <div class="collection-feed">
            <VirtualPhotoGrid items={tiles} {thumbs} selected={selectedIds} selectable={mode!=='view'} selectMode={mode!=='view'} allowReadonlySelection={mode==='delete'} deleteEnabled={!deleteDisabled&&(mode==='view'||mode==='delete')} {contextActions} on:context={e=>contextAction(e.detail)} on:deleteSelection={()=>deleteSelected()} disabled={busy} groupNote={recentOnly?"добавлено":""} on:range={e=>range(e.detail)} on:brokenPreview={e=>brokenThumb(e.detail)} on:open={e=>selectTile(e.detail)} on:toggle={e=>selectTile(e.detail)} on:favorite={e=>favoriteTile(e.detail)}/>
        </div>
    {/if}
    {/if}
</div>
<style>
.collections{min-width:0;height:100%;padding:5px 10px;overflow:auto;color:var(--text-primary)}
.collections.detail-mode{display:flex;flex-direction:column;overflow:hidden;min-height:0}
.collections-top,.detail-head{position:sticky;top:0;z-index:2;background:var(--bg-primary);padding:3px 0}
.overview-head,.detail-head,.create-actions,.actions,.filters,.create-form{display:flex;align-items:center;gap:5px}
.overview-head{justify-content:space-between}
.detail-head{flex:none;min-height:34px;gap:6px;flex-wrap:wrap}
.detail-title{display:flex;align-items:baseline;min-width:0;gap:5px}.detail-title h2{white-space:nowrap;overflow:hidden;text-overflow:ellipsis;max-width:240px}.detail-title small{font-size:10px;color:var(--text-secondary);white-space:nowrap}
.detail-head .filters{margin-left:auto}
h2{font-size:17px;font-weight:650;margin:0;line-height:1.2}h3{font-size:14px;font-weight:620;margin:0}
.section-heading{margin:7px 0 4px}
button,input,select{font:inherit;font-size:11px;color:var(--text-primary);border:1px solid var(--border);border-radius:6px;background:var(--bg-secondary);padding:4px 7px;min-width:0}
button{cursor:pointer}button:hover:not(:disabled){background:var(--bg-grid)}button:disabled{opacity:.45;cursor:default}
.icon-button{display:grid;place-items:center;width:26px;height:26px;padding:3px;flex:none;font-size:17px;line-height:1;background:transparent;border-color:transparent;color:var(--text-secondary)}
.icon-button:hover:not(:disabled){color:var(--text-primary);border-color:var(--border)}.icon-button svg{width:16px;height:16px}.icon-button.accent,.accent{color:var(--accent-on);background:var(--accent-fill);border-color:var(--accent-fill)}
.back-link{width:25px;color:var(--text-primary);border-color:var(--border)}
.compact-action{height:26px;padding:3px 7px}.filters input{width:115px;max-width:25vw}.create-form input{width:115px}
.pin-wrapper{min-width:0}
.pinned-grid,.album-grid,.date-grid{display:grid;gap:5px}
.pinned-grid{grid-template-columns:repeat(auto-fill,minmax(118px,1fr))}
.collection-card,.date-card,.album-card{min-width:0;width:100%;text-align:left;background:var(--bg-secondary);border:1px solid var(--border);border-radius:7px;color:var(--text-primary)}
.collection-card{display:flex;align-items:center;gap:5px;height:37px;padding:5px 6px}
.collection-icon{color:var(--accent);flex:none;font-size:18px;line-height:1;display:grid;place-items:center;width:20px}
.collection-card strong,.album-card strong,.date-card strong{font-size:12px;font-weight:550;white-space:nowrap;overflow:hidden;text-overflow:ellipsis;max-width:100%;min-width:0}
.collection-card strong{white-space:normal;line-height:1.1}
.album-grid{grid-template-columns:repeat(auto-fill,minmax(96px,115px));gap:7px}
.album-card{display:flex;flex-direction:column;gap:3px;background:transparent;border:none;padding:0}
.album-art{width:100%;aspect-ratio:1.6;overflow:hidden;display:grid;place-items:center;background:var(--bg-secondary);border:1px solid var(--border);border-radius:9px;color:var(--text-secondary)}
.album-art svg{width:24px;height:24px}.album-art img{width:100%;height:100%;object-fit:cover}
.person-card{padding:4px;min-height:0}.person-art{aspect-ratio:1;width:min(100%,83px);border-radius:50%;justify-self:center;margin:0 auto}.person-art img{image-orientation:from-image;object-fit:cover}.person-art img.person-key-photo{object-fit:contain}.person-art svg{width:30px;height:30px}
.album-empty{font-size:11px;color:var(--text-secondary);margin:5px 0}
.date-grid{grid-template-columns:repeat(auto-fill,minmax(72px,100px));gap:4px}.year-months{grid-template-columns:repeat(auto-fill,minmax(78px,112px))}
.date-card{display:flex;justify-content:space-between;align-items:center;padding:3px 6px;min-height:24px;gap:3px}.date-card strong{font-size:11px}
.date-card span{color:var(--text-secondary);font-size:12px}
.confirm{border:1px solid var(--warning-border);background:var(--warning-bg);border-radius:6px;padding:5px;margin:3px 0}.confirm p{color:var(--warning);margin:2px 0;font-size:12px}
p{font-size:12px;margin:3px 0;color:var(--text-secondary)}.error{color:var(--danger)!important}.success{color:var(--success)!important}
.empty{padding:10px;text-align:center;color:var(--text-secondary)}
.collection-feed{flex:1;min-height:0;display:flex;flex-direction:column;overflow:hidden}
.sr-only{position:absolute;width:1px;height:1px;overflow:hidden;clip:rect(0,0,0,0);white-space:nowrap}
.pinned-grid{grid-template-columns:repeat(auto-fill,minmax(104px,124px));gap:9px}
.collection-card{height:auto;display:flex;flex-direction:column;align-items:center;gap:5px;padding:5px 4px;background:transparent;border:0}
.pin-art{display:grid;place-items:center;width:76px;height:76px;border-radius:50%;overflow:hidden;background:var(--bg-secondary);border:1px solid var(--border);box-shadow:var(--control-shadow)}
.pin-art img{display:block;width:100%;height:100%;object-fit:cover}.pin-art .collection-icon{font-size:28px;width:auto}
.collection-card strong{text-align:center;max-width:100%;font-size:12px;line-height:1.2}
.source-group-heading{display:flex;align-items:center;gap:6px}.source-group-heading small{font-weight:400;color:var(--text-secondary);font-size:10px}.album-origin{font-size:10px;color:var(--text-secondary)}.album-note{font-size:11px;color:var(--text-secondary);margin:8px 0}
.date-card.year-open{border-color:var(--accent);background:var(--bg-grid)}.year-all{font-size:11px}
@supports(backdrop-filter:blur(10px)){.detail-head{background:var(--glass);backdrop-filter:blur(10px)}}
@media(prefers-reduced-transparency:reduce),(forced-colors:active){.detail-head{background:var(--glass-solid);backdrop-filter:none}}
    .people-partial{margin:8px 0}
</style>
