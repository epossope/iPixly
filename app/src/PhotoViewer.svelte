<script lang="ts">
    import { createEventDispatcher, onMount } from 'svelte';
    import {invoke} from '@tauri-apps/api/core';
    import NativeVideoPane from './NativeVideoPane.svelte';
    export let name:string;
    export let detail='';
    export let mediaKey='';
    export let image:string|null=null;
    export let video:string|null=null;
    export let poster:string|null=null;
    export let busy=false;
    export let quality='';
    export let message='';
    export let live=false;
    export let liveLabel="◎ Воспроизвести Live Photo";
    export let playingLive=false;
    export let canPrevious=false;
    export let canNext=false;
    export let selectable=false;
    export let selected=false;
    export let favorite=false;
    export let localActions=false;
    export let deleteAvailable=false;
    export let deleteDisabled=false;
    export let hidden=false;
    export let externalPlayback=false;
    export let retryImage=false;
    export let decoderBootstrap='';
    export let nativeMedia:{archivePath:string;assetId:number;relPath:string;browseSession?:number|null}|{previewRequest:string}|null=null;

    let nativeMode=false,nativeAvailable:boolean|null=null,nativeChecked=false,nativeIdentity='',nativeAttempted=false,nativeSuspended=false;
    let nativeStop:(()=>void)|null=null,manualLiveName='',autoLiveTrial=false,autoLiveFailed=false;
    let decoderMissingConfirmed=false,decoderBusy=false,decoderNotice='',decoderManual=false;
    const decoderZipUrl='https://github.com/mpv-player/mpv/releases/download/v0.42.0/libmpv-v0.42.0-x86_64-w64-mingw32-lgpl.zip';
    let previousBootstrap='';
    function onBootstrap(state:string){
        if(state===previousBootstrap)return;
        previousBootstrap=state;
        if(state==='ready'&&nativeMedia&&nativeAvailable!==true&&!disposed)void probeNative();
    }
    $: onBootstrap(decoderBootstrap);
    $: decoderPreparing=decoderBootstrap==='checking'||decoderBootstrap==='downloading';
    async function probeNative(){
        try{
            const result=await Promise.race([
                invoke<boolean>('native_video_available').then(available=>({available,confirmed:true})),
                new Promise<{available:boolean;confirmed:boolean}>(resolve=>setTimeout(()=>resolve({available:false,confirmed:false}),2000))
            ]);
            if(!disposed){nativeAvailable=result.available;decoderMissingConfirmed=result.confirmed&&!result.available}
        }catch{if(!disposed){nativeAvailable=false;decoderMissingConfirmed=false}}
    }
    async function provisionDecoder(manual:boolean){
        // Explicit click only; absence must have been verified by actual IPC.
        if(!nativeMedia||nativeAvailable!==false||!decoderMissingConfirmed||decoderBusy||disposed)return;
        const key=nativeIdentity;decoderBusy=true;decoderNotice=manual?'Проверяем выбранный архив…':'Скачиваем и проверяем официальный видеодекодер…';
        try{
            const installed=await invoke<boolean>(manual?'provision_decoder_zip':'provision_official_decoder');
            if(disposed)return;
            if(!installed){decoderNotice='Установка отменена.';return}
            const available=await invoke<boolean>('native_video_available');
            if(disposed)return;
            if(!available){decoderNotice='Декодер пока недоступен. Проверьте установку.';return}
            if(nativeIdentity!==key)nativeAttempted=true;
            nativeAvailable=true;decoderMissingConfirmed=false;decoderManual=false;decoderNotice='';
            if(nativeIdentity===key&&nativeMedia&&!document.hidden)beginNative(false);
        }catch(e){
            if(!disposed){decoderNotice=String(e);decoderManual=true}
        }finally{if(!disposed)decoderBusy=false}
    }
    let trialTimer:ReturnType<typeof setTimeout>|undefined;

    let infoOpen=false,infoIdentity='',browserNode:HTMLVideoElement,browserReady=false,browserPaused=true,browserEnded=false;
    let browserPosition=0,browserDuration=0,browserVolume=70,browserMuted=false,browserSeekDragging=false,browserVolumeDragging=false,browserLastAudible=70;
    let fallbackTimer:ReturnType<typeof setTimeout>|undefined,autoFallbackAttempted=false,autoFallbackActive=false,autoFallbackPending=false,disposed=false;
    $: if(infoIdentity!==name+'|'+detail){infoIdentity=name+'|'+detail;infoOpen=false;}
    $: infoParts=detail.split(' · ');
    $: infoDate=(infoParts[0]??'').replace(/ \((?:файл|каталог)\)$/,'');
    $: infoDateLabel=(infoParts[0]??'').includes('(файл)')?'Дата файла':(infoParts[0]??'').includes('(каталог)')?'Дата в каталоге':'Дата';
    $: infoSize=infoParts.slice(1).join(' · ');
    function clearFallback(){if(fallbackTimer)clearTimeout(fallbackTimer);fallbackTimer=undefined;autoFallbackPending=false}
    function scheduleAutoFallback(failed:boolean,available:boolean|null,key:string,posterReady:boolean){
        if(!failed||available!==true||!key||autoFallbackAttempted||disposed||document.hidden)return;
        const waitForStableSurface=nativeMedia&&!('previewRequest' in nativeMedia)&&!posterReady;
        autoFallbackAttempted=true;autoFallbackPending=true;
        // Browser really failed or did not produce a decoded frame. Only one
        // deferred native attempt on the current viewer, never during mounting.
        fallbackTimer=setTimeout(()=>{
            fallbackTimer=undefined;autoFallbackPending=false;
            if(disposed||document.hidden||!autoLiveFailed||nativeIdentity!==key||!nativeMedia)return;
            beginNative(true);
        },waitForStableSurface?1100:450);
    }
    $: scheduleAutoFallback(autoLiveFailed,nativeAvailable,nativeIdentity,!!(poster||image));
    function browserUpdate(node:HTMLVideoElement){
        if(!browserSeekDragging)browserPosition=Number.isFinite(node.currentTime)?node.currentTime:0;
        browserDuration=Number.isFinite(node.duration)?node.duration:0;
        if(!browserVolumeDragging)browserVolume=Math.round(node.volume*100);
        browserPaused=node.paused;browserEnded=node.ended;browserMuted=node.muted||node.volume===0;
    }
    function browserPlay(){
        const node=browserNode;if(!node||!browserReady)return;
        if(node.paused||node.ended){if(node.ended)node.currentTime=0;void node.play().catch(()=>{})}else node.pause();
    }
    function browserSeek(){browserSeekDragging=false;if(browserNode&&Number.isFinite(browserPosition)){browserNode.currentTime=Math.max(0,Math.min(browserDuration,browserPosition));}}
    function browserSetVolume(){
        browserVolumeDragging=false;if(!browserNode)return;
        browserVolume=Math.max(0,Math.min(100,browserVolume));browserNode.volume=browserVolume/100;browserNode.muted=false;
        if(browserVolume>0)browserLastAudible=browserVolume;
    }
    function browserMute(){if(!browserNode)return;if(browserMuted){browserVolume=browserVolume||browserLastAudible;browserSetVolume();}else{browserLastAudible=browserVolume||70;browserNode.muted=true;}}
    function clockTime(value:number){const seconds=Math.max(0,Math.floor(Number.isFinite(value)?value:0));return Math.floor(seconds/60)+':'+String(seconds%60).padStart(2,'0')}
    function fraction(value:number,max:number){return max>0?Math.max(0,Math.min(100,100*value/max)):0}

    function registerNativeStop(stop:()=>void){nativeStop=stop;return()=>{if(nativeStop===stop)nativeStop=null}}
    function clearTrial(){if(trialTimer)clearTimeout(trialTimer);trialTimer=undefined}
    function syncNative(media:typeof nativeMedia,available:boolean|null,isLive:boolean,manual:string,viewerName:string,viewerDetail:string){
        const key=media?'previewRequest' in media?'usb:'+media.previewRequest:media.archivePath+'|'+media.assetId+'|'+media.relPath+'|'+(media.browseSession??''):'';
        if(key!==nativeIdentity){
            nativeStop?.();clearTrial();clearFallback();nativeIdentity=key;nativeMode=false;nativeAttempted=false;nativeSuspended=false;autoLiveTrial=false;autoLiveFailed=false;autoFallbackAttempted=false;autoFallbackActive=false;
        }
        if(media&&!nativeChecked){nativeChecked=true;void probeNative()}
        // Automatic Live Photo must never create the foreign GPU HWND during the
        // viewer transition. Let the ordinary WebView prove a decoded frame;
        // at most one delayed native fallback after a genuine browser failure.
        if(media&&isLive&&manual!==viewerName+'|'+viewerDetail&&!nativeAttempted){
            nativeAttempted=true;
            // For local folders the WebView has no original-file permission.
            // Wait for the still, then make a single delayed native attempt.
            // USB retains its safe temporary browser trial. Never transcode
            // automatically merely because direct original playback is removed.
            if(!('previewRequest' in media)){
                autoLiveTrial=false;autoLiveFailed=true;
            }else{
                autoLiveTrial=true;
                trialTimer=setTimeout(()=>{trialTimer=undefined;if(nativeIdentity===key&&!document.hidden)dispatch('nativeexit','unavailable')},180);
            }
            return;
        }
        if(media&&available===true&&!nativeAttempted&&!document.hidden){
            nativeAttempted=true;nativeMode=true;zoomOpen=false;dispatch('nativeenter');
        }
        if(media&&available===false&&!nativeAttempted){nativeAttempted=true;dispatch('nativeexit','unavailable')}
    }
    $: syncNative(nativeMedia,nativeAvailable,playingLive,manualLiveName,name,detail);
    function stopNative(reason:'user'|'hidden'|'error'){
        const fallback=autoFallbackActive;autoFallbackActive=false;nativeMode=false;nativeSuspended=reason==='hidden';
        if(fallback&&reason==='error'){autoLiveFailed=true;return}
        dispatch('nativeexit',reason)
    }
    function beginNative(automatic:boolean){
        if(nativeMedia&&nativeAvailable===true&&!document.hidden&&!disposed){
            clearTrial();clearFallback();if(!automatic)manualLiveName=name+'|'+detail;
            autoFallbackActive=automatic;autoLiveTrial=false;autoLiveFailed=false;nativeMode=true;nativeSuspended=false;dispatch('nativeenter');
        }
    }
    function resumeNative(){beginNative(false)}
    function closeViewer(){disposed=true;clearTrial();clearFallback();nativeStop?.();nativeMode=false;dispatch('close')}
    function navigate(direction:'previous'|'next'){clearTrial();clearFallback();nativeStop?.();nativeMode=false;manualLiveName='';dispatch(direction)}
    function toggleLive(){clearTrial();clearFallback();nativeStop?.();nativeMode=false;manualLiveName=playingLive?'':name+'|'+detail;dispatch('live')}
    const dispatch=createEventDispatcher();
    let closeButton:HTMLButtonElement;
    let dialog:HTMLDivElement;



    let stage:HTMLElement,stageWidth=0,stageHeight=0,photoWidth=0,photoHeight=0;
    let rotation=0,zoomScale=1,zoomOpen=false,photoIdentity='';
    let wheelTotal=0,wheelDirection=0,lastWheelAt=0,lastNavigateAt=-Infinity;
    let dragPointer:number|null=null,dragX=0,dragY=0,dragLeft=0,dragTop=0;
    $: stillMode=!!(image||poster)&&!nativeMode&&!video&&!nativeSuspended&&(!nativeMedia||autoLiveFailed);
    $: if(photoIdentity!==(mediaKey||name+'|'+detail)){
        photoIdentity=mediaKey||name+'|'+detail;rotation=0;zoomScale=1;zoomOpen=false;
        photoWidth=0;photoHeight=0;dragPointer=null;
        if(stage){stage.scrollLeft=0;stage.scrollTop=0}
    }
    $: if(!stillMode)zoomOpen=false;
    $: rad=rotation*Math.PI/180;
    $: rotatedWidth=Math.abs(Math.cos(rad))*photoWidth+Math.abs(Math.sin(rad))*photoHeight;
    $: rotatedHeight=Math.abs(Math.sin(rad))*photoWidth+Math.abs(Math.cos(rad))*photoHeight;
    $: fitScale=rotatedWidth&&rotatedHeight?Math.min(1,Math.max(1,stageWidth-32)/rotatedWidth,Math.max(1,stageHeight-20)/rotatedHeight):1;
    $: photoScale=fitScale*zoomScale;
    $: canvasWidth=Math.max(stageWidth,Math.ceil(rotatedWidth*photoScale)+24);
    $: canvasHeight=Math.max(stageHeight,Math.ceil(rotatedHeight*photoScale)+16);
    function loadedPhoto(e:Event){const img=e.currentTarget as HTMLImageElement;photoWidth=img.naturalWidth;photoHeight=img.naturalHeight;}
    function setZoom(value:number){
        if(!stillMode||!Number.isFinite(value))return;
        const old=zoomScale;zoomScale=Math.max(1,Math.min(5,value));
        if(stage&&old!==zoomScale){const x=(stage.scrollLeft+stage.clientWidth/2)/Math.max(1,stage.scrollWidth),y=(stage.scrollTop+stage.clientHeight/2)/Math.max(1,stage.scrollHeight);
            requestAnimationFrame(()=>{if(stage?.isConnected&&stillMode){stage.scrollLeft=x*stage.scrollWidth-stage.clientWidth/2;stage.scrollTop=y*stage.scrollHeight-stage.clientHeight/2}})}
    }
    function rotatePhoto(){if(stillMode){rotation=(rotation+90)%360;requestAnimationFrame(()=>{if(stage?.isConnected&&stillMode){stage.scrollLeft=(stage.scrollWidth-stage.clientWidth)/2;stage.scrollTop=(stage.scrollHeight-stage.clientHeight)/2}})}}
    function viewerWheel(e:WheelEvent){
        if(nativeMode||nativeSuspended||!(e.target instanceof Element)||e.target.closest('button,input,select,a,[role=slider]'))return;
        if(!stillMode&&!video)return;
        e.preventDefault();
        if(e.ctrlKey){if(stillMode)setZoom(zoomScale*(e.deltaY<0?1.12:1/1.12));return}
        let delta=e.deltaY||e.deltaX;if(!delta)return;
        if(e.deltaMode===1)delta*=16;else if(e.deltaMode===2)delta*=stageHeight||480;
        const now=performance.now(),dir=Math.sign(delta);
        if(now-lastWheelAt>180||dir!==wheelDirection)wheelTotal=0;
        lastWheelAt=now;wheelDirection=dir;wheelTotal+=Math.abs(delta);
        if(wheelTotal<45||now-lastNavigateAt<300)return;
        wheelTotal=0;lastNavigateAt=now;
        if(dir>0&&canNext)navigate('next');else if(dir<0&&canPrevious)navigate('previous');
    }
    function startPan(e:PointerEvent){
        if(!stillMode||zoomScale<=1||e.button!==0||!(e.target instanceof HTMLImageElement))return;
        dragPointer=e.pointerId;dragX=e.clientX;dragY=e.clientY;dragLeft=stage.scrollLeft;dragTop=stage.scrollTop;
        stage.setPointerCapture(e.pointerId);e.preventDefault();
    }
    function movePan(e:PointerEvent){if(dragPointer!==e.pointerId)return;stage.scrollLeft=dragLeft+dragX-e.clientX;stage.scrollTop=dragTop+dragY-e.clientY}
    function endPan(e:PointerEvent){if(dragPointer===e.pointerId){dragPointer=null;if(stage.hasPointerCapture(e.pointerId))stage.releasePointerCapture(e.pointerId)}}
    function watchVideo(node:HTMLVideoElement){
        const trial=autoLiveTrial;let fired=false,decoded=false,playStarted=false,playTimer:ReturnType<typeof setTimeout>|undefined;
        browserReady=false;browserSeekDragging=false;browserVolumeDragging=false;browserUpdate(node);
        const fail=()=>{
            if(fired||!node.isConnected)return;fired=true;
            if(trial){autoLiveFailed=true;node.pause()}else dispatch('mediaerror')
        };
        const check=()=>{
            browserUpdate(node);
            if(node.readyState>=2&&node.videoWidth>0){
                decoded=true;browserReady=true;
                if(trial&&!playStarted){
                    playStarted=true;
                    playTimer=setTimeout(()=>{if(node.isConnected&&!document.hidden)void node.play().catch(e=>{
                        // A browser autoplay policy is not a decoder failure.
                        if(e?.name!=='NotAllowedError')fail();
                    })},180)
                }
            }
        };
        const update=()=>browserUpdate(node);
        const timer=setTimeout(()=>{check();if(!decoded)fail()},trial?4000:25000);
        node.addEventListener('loadeddata',check);node.addEventListener('playing',check);node.addEventListener('error',fail);
        for(const ev of ['loadedmetadata','durationchange','timeupdate','play','pause','ended','volumechange'])node.addEventListener(ev,update);
        check();
        return {destroy(){clearTimeout(timer);if(playTimer)clearTimeout(playTimer);node.removeEventListener('error',fail);node.removeEventListener('loadeddata',check);node.removeEventListener('playing',check);
            for(const ev of ['loadedmetadata','durationchange','timeupdate','play','pause','ended','volumechange'])node.removeEventListener(ev,update);
        }};
    }


    onMount(()=>{const prev=document.activeElement as HTMLElement|null;closeButton?.focus();return()=>{disposed=true;clearTrial();clearFallback();nativeStop?.();if(prev?.isConnected)prev.focus()}});
    function key(e:KeyboardEvent){
        // Don't take arrow keys from native video controls.
        if(e.key==='Escape'){e.preventDefault();closeViewer();return}
        if(e.target instanceof HTMLVideoElement||e.target instanceof HTMLInputElement||e.target instanceof Node&&e.target!==window&&e.target!==document.body&&!dialog.contains(e.target))return;
        if(e.key==='Delete'&&deleteAvailable&&!deleteDisabled&&!e.repeat&&!e.ctrlKey&&!e.altKey&&!e.metaKey){e.preventDefault();dispatch('delete');return}
        if(e.key==='ArrowLeft'&&canPrevious){e.preventDefault();navigate('previous')}
        if(e.key==='ArrowRight'&&canNext){e.preventDefault();navigate('next')}
    }
</script>

<svelte:window on:keydown={key}/>
<div class="photo-viewer" bind:this={dialog} role="dialog" aria-modal="false" aria-label={'Просмотр '+name}>
    <header class="viewer-bar">
        <div class="viewer-leading">
            <button type="button" class="viewer-back icon-button" bind:this={closeButton} on:click={closeViewer} aria-label="Закрыть просмотр" title="Назад (Esc)">
                <svg viewBox="0 0 24 24" aria-hidden="true"><path d="m15 5-7 7 7 7"/></svg>
            </button>
        </div>
        <nav class="viewer-navigation" aria-label="Навигация по медиатеке">
            <button class="viewer-arrow left icon-button" type="button" aria-label="Предыдущий файл" title="Предыдущий файл" disabled={!canPrevious} on:click={()=>navigate('previous')}><svg viewBox="0 0 24 24" aria-hidden="true"><path d="m14.5 6-6 6 6 6"/></svg></button>
            {#if live}<button type="button" class="live-play icon-button" class:active={playingLive} aria-pressed={playingLive} aria-label={playingLive?"Показать фото":liveLabel} title={playingLive?'Показать фото':'Воспроизвести Live Photo'} on:click={toggleLive}><svg viewBox="0 0 24 24" aria-hidden="true">{#if playingLive}<circle cx="12" cy="12" r="4.4"/>{:else}<path d="m10 8.5 5 3.5-5 3.5Z" fill="currentColor"/>{/if}<circle cx="12" cy="12" r="8.2" stroke-dasharray="2.2 2.4"/></svg><span>LIVE</span></button>{/if}
            <button class="viewer-arrow right icon-button" type="button" aria-label="Следующий файл" title="Следующий файл" disabled={!canNext} on:click={()=>navigate('next')}><svg viewBox="0 0 24 24" aria-hidden="true"><path d="m9.5 6 6 6-6 6"/></svg></button>
        </nav>
        <div class="viewer-actions">
            {#if selectable}<button type="button" class="icon-button" class:active={selected} aria-label={selected?'Снять выбор':'Выбрать'} aria-pressed={selected} title={selected?'Снять выбор':'Выбрать'} on:click={()=>dispatch('toggle')}><svg viewBox="0 0 24 24" aria-hidden="true"><circle cx="12" cy="12" r="9"/><path d="m8 12 3 3 5-6" opacity={selected?1:0.4}/></svg></button>{/if}
            {#if localActions}<button type="button" class="icon-button heart" class:active={favorite} aria-pressed={favorite} on:click={()=>dispatch('favorite')} aria-label="Избранное" title={favorite?'Убрать из избранного':'В избранное'}><svg viewBox="0 0 24 24" aria-hidden="true" fill={favorite?'currentColor':'none'}><path d="M12 20c-1.6-1.2-7.9-5.8-8.3-9.6C3.2 7.1 5.3 5.2 8 5.2c1.7 0 3.1.9 4 2.3.9-1.4 2.3-2.3 4-2.3 2.7 0 4.8 1.9 4.3 5.2C19.9 14.2 13.6 18.8 12 20Z"/></svg></button><button type="button" class="icon-button" class:active={hidden} aria-label={hidden?'Показать':'Скрыть'} title={hidden?'Показать':'Скрыть'} on:click={()=>dispatch('hide')}><svg viewBox="0 0 24 24" aria-hidden="true"><path d="M2.5 12s3.6-6.2 9.5-6.2S21.5 12 21.5 12s-3.6 6.2-9.5 6.2S2.5 12 2.5 12Z"/><circle cx="12" cy="12" r="2.7"/>{#if hidden}<path d="M4 3.8 20 20.2" stroke-width="2.3"/>{/if}</svg></button>{/if}
            <button type="button" class="icon-button rotate-photo" disabled={!stillMode} aria-label="Повернуть фото на 90 градусов" title="Повернуть на 90° (только просмотр)" on:click={rotatePhoto}><svg viewBox="0 0 24 24" aria-hidden="true"><path d="M20 5v5h-5M20 10a8 8 0 1 0 .1 4"/></svg></button>
            <button type="button" class="icon-button zoom-toggle" class:active={zoomOpen} disabled={!stillMode} aria-label="Масштаб" aria-expanded={zoomOpen} on:click={()=>zoomOpen=!zoomOpen} title="Масштаб (Ctrl + колесо)"><svg viewBox="0 0 24 24" aria-hidden="true"><circle cx="10.5" cy="10.5" r="5.8"/><path d="m15 15 4.5 4.5M8 10.5h5M10.5 8v5"/></svg></button>
            {#if deleteAvailable}<button type="button" class="icon-button viewer-delete" disabled={deleteDisabled} aria-label="Удалить из архива" title="В корзину iPixly (Delete)" on:click={()=>dispatch('delete')}><svg viewBox="0 0 24 24" aria-hidden="true"><path d="M4 7h16M9 7V4h6v3M6 7l1 13h10l1-13M10 11v5M14 11v5"/></svg></button>{/if}
            <button type="button" class="icon-button" class:active={infoOpen} aria-label="Информация о файле" aria-expanded={infoOpen} aria-controls="viewer-info" title="Информация" on:click={()=>infoOpen=!infoOpen}><svg viewBox="0 0 24 24" aria-hidden="true"><circle cx="12" cy="12" r="9"/><path d="M12 11v5"/><circle cx="12" cy="7.7" r=".9" fill="currentColor" stroke="none"/></svg></button>
        </div>
    </header>
    {#if infoOpen}<section class="viewer-info" id="viewer-info" aria-label="Информация о файле">
        <div class="viewer-info-name"><span>Имя файла</span><strong title={name}>{name}</strong></div>
        {#if infoDate}<div><span>{infoDateLabel}</span><strong>{infoDate}</strong></div>{/if}
        {#if infoSize}<div><span>Размер</span><strong>{infoSize}</strong></div>{/if}
    </section>{/if}
    <div class="viewer-stage-shell">
    <main class="viewer-stage" class:photo-stage={stillMode} class:zoomed={stillMode&&zoomScale>1} class:dragging={dragPointer!==null} class:native-stage={nativeMode} bind:this={stage} bind:clientWidth={stageWidth} bind:clientHeight={stageHeight} on:wheel|nonpassive={viewerWheel} on:pointerdown={startPan} on:pointermove={movePan} on:pointerup={endPan} on:pointercancel={endPan}>
        {#if nativeMode&&nativeMedia}
            {#key nativeIdentity}
                <NativeVideoPane registerStop={registerNativeStop} media={nativeMedia} on:stop={e=>stopNative(e.detail)}/>
            {/key}
        {:else if nativeSuspended}
            <div class="viewer-empty"><button class="resume-native compact-play" on:click={resumeNative}>Продолжить</button></div>
        {:else if autoLiveFailed}
            {#if poster||image}{#key photoIdentity}<div class="photo-canvas" style:width={canvasWidth+'px'} style:height={canvasHeight+'px'}><img src={poster??image??''} alt={name} draggable="false" on:load={loadedPhoto} style:width={photoWidth?photoWidth*photoScale+'px':undefined} style:height={photoHeight?photoHeight*photoScale+'px':undefined} style:transform={'translate(-50%, -50%) rotate('+rotation+'deg)'}/></div>{/key}{:else}<div class="viewer-empty"><p>Видео недоступно. Оригинал сохранён.</p></div>{/if}
        {:else if nativeMedia&&nativeAvailable===null&&!autoLiveTrial}
            <div class="viewer-empty"><p>Открываем видео…</p></div>
        {:else if video}
            {#key video}
                <video bind:this={browserNode} src={video} poster={poster??undefined} autoplay={!autoLiveTrial} playsinline preload="auto" use:watchVideo aria-label="Видео"><track kind="captions"/></video>
            {/key}
        {:else if image||poster}
            {#key photoIdentity}<div class="photo-canvas" style:width={canvasWidth+'px'} style:height={canvasHeight+'px'}><img src={image??poster??''} alt={name} draggable="false" on:load={loadedPhoto} style:width={photoWidth?photoWidth*photoScale+'px':undefined} style:height={photoHeight?photoHeight*photoScale+'px':undefined} style:transform={'translate(-50%, -50%) rotate('+rotation+'deg)'} on:error={()=>{if(!autoLiveTrial)dispatch('mediaerror')}}/></div>{/key}
        {:else}
            <div class="viewer-empty"><svg viewBox="0 0 24 24" aria-hidden="true"><rect x="3" y="4" width="18" height="16" rx="3"/><circle cx="8.5" cy="8.5" r="1.5"/><path d="m3 17 6-5 4 3-3 5"/></svg><p>{busy?'Загружаем файл…':'Предпросмотр недоступен'}</p></div>
        {/if}
        {#if !busy&&!video&&!nativeMode&&image&&/\.(heic|heif|avif)$/i.test(name)&&quality==='Предпросмотр'}
            <div class="viewer-quality">Предпросмотр · оригинал сохранён</div>
        {/if}
        {#if busy&&!nativeMode&&!autoLiveFailed}<div class="viewer-loading" role="status"><i></i> Подготовка…</div>{/if}
    </main>
    {#if zoomOpen&&stillMode}<div class="viewer-zoom-panel" role="group" aria-label="Масштаб фото">
        <span>−</span><input type="range" min="1" max="5" step="0.05" value={zoomScale} aria-label="Масштаб фото" on:input={e=>setZoom(Number(e.currentTarget.value))}/><span>+</span><span class="zoom-percent">{Math.round(zoomScale*100)}%</span>
    </div>{/if}
    </div>
    {#if video&&!nativeMode&&!nativeSuspended&&!autoLiveFailed}
        <div class="browser-transport" role="group" aria-label="Управление видео">
            <button class="transport-button" type="button" disabled={!browserReady} on:click={browserPlay} aria-label={browserPaused||browserEnded?'Воспроизвести':'Пауза'} title={browserPaused||browserEnded?'Воспроизвести':'Пауза'}><svg viewBox="0 0 24 24" aria-hidden="true">{#if browserPaused||browserEnded}<path d="m8 5 12 7-12 7Z" fill="currentColor" stroke="none"/>{:else}<path d="M9 5v14M15 5v14" stroke-width="3.3"/>{/if}</svg></button>
            <span class="transport-time">{clockTime(browserPosition)}</span>
            <input class="scrub" type="range" aria-label="Позиция видео" min="0" max={browserDuration} step="0.1" bind:value={browserPosition} style={'--progress:'+fraction(browserPosition,browserDuration)+'%'} disabled={!browserReady||!browserDuration} on:pointerdown={()=>browserSeekDragging=true} on:pointercancel={()=>browserSeekDragging=false} on:change={browserSeek}/>
            <span class="transport-time">{clockTime(browserDuration)}</span>
            <button type="button" class="transport-button speaker" on:click={browserMute} disabled={!browserReady} aria-label={browserMuted?'Включить звук':'Выключить звук'} title={browserMuted?'Включить звук':'Выключить звук'}><svg viewBox="0 0 24 24" aria-hidden="true"><path d="M4 10v4h3l5 4V6l-5 4Z"/>{#if browserMuted}<path d="m16 9 5 6m0-6-5 6"/>{:else}<path d="M15 9.2a4 4 0 0 1 0 5.6m2.5-8.2a7.7 7.7 0 0 1 0 10.8"/>{/if}</svg></button>
            <input class="volume" type="range" aria-label="Громкость" min="0" max="100" step="1" bind:value={browserVolume} style={'--progress:'+browserVolume+'%'} disabled={!browserReady} on:pointerdown={()=>browserVolumeDragging=true} on:pointercancel={()=>browserVolumeDragging=false} on:change={browserSetVolume}/>
        </div>
    {/if}
    {#if !nativeMode&&(autoLiveFailed||externalPlayback||retryImage||nativeMedia&&decoderBootstrap==='downloading'||(!video&&!image&&!poster&&message&&!busy)||nativeMedia&&decoderMissingConfirmed&&nativeAvailable===false&&!decoderPreparing)}
        <footer class="viewer-footer">
            {#if nativeMedia&&decoderBootstrap==='downloading'}<span role="status" class="viewer-message">Подготавливаем воспроизведение видео…</span>{/if}
            {#if retryImage}<button type="button" class="compact-play" on:click={()=>dispatch('retry')}>Повторить</button>{/if}
            {#if autoLiveFailed&&autoFallbackPending}<span class="viewer-message" role="status">Готовим воспроизведение Live Photo…</span>{/if}
            {#if autoLiveFailed&&nativeMedia&&nativeAvailable===true&&!nativeSuspended&&!autoFallbackPending}<button type="button" class="embedded-play compact-play" on:click={resumeNative}>Воспроизвести</button>{/if}
            {#if autoLiveFailed&&nativeAvailable===false&&!busy}<button type="button" class="compact-play" on:click={()=>{autoLiveFailed=false;autoLiveTrial=false;dispatch('mediaerror')}}>Воспроизвести</button>{/if}
            {#if externalPlayback&&nativeAvailable===true}<button type="button" class="compact-play" on:click={resumeNative}>Повторить</button>{/if}
            {#if externalPlayback}<button type="button" class="compact-play" on:click={()=>dispatch('external')}>Другой плеер</button>{/if}
            {#if nativeMedia&&decoderMissingConfirmed&&nativeAvailable===false&&!decoderPreparing}
                <div class="decoder-install" aria-label="Необязательный видеодекодер">
                    <button type="button" class="compact-play decoder-action" disabled={decoderBusy} aria-busy={decoderBusy} on:click={()=>provisionDecoder(false)}>{decoderBusy?'Установка…':'Настроить видео'}</button>
                    <button type="button" class="decoder-manual" disabled={decoderBusy} aria-expanded={decoderManual} on:click={()=>decoderManual=!decoderManual}>Из ZIP</button>
                    {#if decoderNotice}<span class="viewer-message" role="status">{decoderNotice}</span>{/if}
                    {#if decoderManual}
                        <div class="decoder-zip"><small>Скачайте официальный ZIP и выберите архив:</small>
                            <input type="text" aria-label="Официальная ссылка на ZIP декодера" value={decoderZipUrl} readonly on:focus={e=>e.currentTarget.select()}/>
                            <button type="button" class="compact-play" disabled={decoderBusy} on:click={()=>provisionDecoder(true)}>Выбрать ZIP…</button>
                        </div>
                    {/if}
                </div>
            {/if}
            {#if message&&!busy&&!video&&(!image&&!poster||retryImage)}<span class="viewer-message" role="status">{message}</span>{/if}
        </footer>
    {/if}
</div>
<style>
.photo-viewer{position:fixed;inset:0;z-index:1200;display:flex;flex-direction:column;background:var(--media-bg);color:var(--text-primary);font:inherit;overflow:hidden}
.viewer-bar{height:44px;flex:none;display:grid;grid-template-columns:1fr auto 1fr;align-items:center;padding:0 10px;background:var(--glass-solid);border-bottom:1px solid var(--border)}
.viewer-leading,.viewer-navigation,.viewer-actions{display:flex;align-items:center;gap:4px}
.viewer-actions{justify-content:flex-end;min-width:0}
.icon-button,.transport-button{display:grid;place-items:center;width:34px;height:34px;border:0;background:transparent;border-radius:7px;padding:0;color:var(--text-primary);cursor:pointer;flex:none}
.icon-button svg,.transport-button svg{width:19px;height:19px;fill:none;stroke:currentColor;stroke-width:1.65;stroke-linecap:round;stroke-linejoin:round}
.icon-button:hover:not(:disabled){background:var(--hover);color:var(--text-primary)}.transport-button:hover:not(:disabled){background:#ffffff0e;color:#fff}
.icon-button.viewer-delete{color:var(--danger)}.icon-button.viewer-delete:hover:not(:disabled){color:var(--danger);background:var(--danger-bg)}
.icon-button:disabled,.transport-button:disabled{opacity:.24;cursor:default}
.icon-button.active{color:var(--accent);background:var(--selection)}.icon-button.heart.active{color:#d96b7d;background:transparent}.icon-button.heart.active svg{fill:currentColor}
.viewer-back svg{width:21px;height:21px}
.viewer-arrow{height:30px;width:30px}
.live-play{box-sizing:border-box;display:inline-flex;align-items:center;justify-content:center;flex:none;width:64px;min-width:64px;height:28px;gap:4px;padding:0 6px;border-radius:14px;font-size:10px;line-height:1;letter-spacing:.3px;font-weight:650;white-space:nowrap}
.live-play svg{width:17px;height:17px;flex:none}.live-play span{display:block;line-height:1;white-space:nowrap}
.live-play.active,.live-play.active:hover:not(:disabled){color:var(--warning);background:var(--warning-bg)}
.viewer-info{flex:none;background:var(--bg-secondary);border-bottom:1px solid var(--border);display:flex;justify-content:center;gap:30px;padding:9px 16px;min-height:48px;overflow:hidden}
.viewer-info>div{display:flex;flex-direction:column;gap:3px;min-width:0;font-size:12px}.viewer-info-name{max-width:45%}.viewer-info strong{font-weight:500;white-space:nowrap;overflow:hidden;text-overflow:ellipsis}.viewer-info span{font-size:10px;color:var(--text-secondary)}
.viewer-stage{flex:1;min-height:0;min-width:0;position:relative;display:grid;place-items:center;padding:8px 20px;overflow:auto;background:#101010}
.viewer-quality{position:absolute;bottom:12px;padding:5px 9px;border-radius:6px;background:#242424cc;color:#ddd;font-size:11px;text-align:center;max-width:90%}.viewer-stage img{image-orientation:from-image}
.viewer-stage img,.viewer-stage video{max-width:100%;max-height:100%;object-fit:contain;border-radius:2px;min-height:0}
.viewer-stage.native-stage{display:flex;align-items:stretch;justify-content:stretch;overflow:hidden;padding:6px 14px 0}
.viewer-stage.photo-stage{display:block;padding:0;overscroll-behavior:contain}
.photo-canvas{position:relative;min-width:100%;min-height:100%;overflow:hidden}
.photo-canvas img{position:absolute;left:50%;top:50%;max-width:none;max-height:none;object-fit:contain;user-select:none;touch-action:none}
.viewer-stage.zoomed .photo-canvas img{cursor:grab}.viewer-stage.dragging .photo-canvas img{cursor:grabbing}
.viewer-stage-shell{position:relative;display:flex;flex:1;min-height:0;min-width:0}.viewer-zoom-panel{position:absolute;z-index:3;top:8px;right:10px;display:flex;align-items:center;gap:6px;padding:4px 8px;background:var(--glass-solid);color:var(--text-secondary);border:1px solid var(--border);border-radius:8px;font-size:10px;box-shadow:0 3px 12px #0003}
.viewer-zoom-panel input{width:min(110px,22vw);margin:0;accent-color:var(--accent-fill)}.zoom-percent{min-width:36px;text-align:right}
.viewer-empty{display:grid;place-items:center;text-align:center;color:#939396;font-size:13px}.viewer-empty svg{width:46px;height:46px;fill:none;stroke:currentColor;stroke-width:1.4;stroke-linejoin:round}
.viewer-loading{position:absolute;bottom:14px;padding:6px 12px;background:#242424c9;border-radius:8px;font-size:12px;color:#bbb;display:flex;gap:7px;align-items:center}
.viewer-loading i{width:12px;height:12px;border:1px solid #ffffff44;border-top-color:#fff;border-radius:50%;animation:spin .8s linear infinite}@keyframes spin{to{transform:rotate(360deg)}}
.browser-transport{width:min(690px,calc(100% - 32px));height:42px;flex:none;display:flex;align-items:center;gap:9px;align-self:center;padding:0 6px 5px;color:#c6c6c8}
.transport-button{width:31px;height:30px;color:#e3e5e7}.transport-button svg{width:18px;height:18px}
.transport-time{font-variant-numeric:tabular-nums;font-size:11px;min-width:29px;text-align:center;color:#b0b0b3}
.browser-transport input{appearance:none;height:4px;margin:0;border:0;border-radius:5px;outline-offset:5px;background:linear-gradient(to right,#d1d1d2 0 var(--progress),#454548 var(--progress) 100%);cursor:pointer}
.browser-transport input::-webkit-slider-thumb{appearance:none;background:#e5e5e7;width:10px;height:10px;border:0;border-radius:50%}
.browser-transport input:disabled{opacity:.35;cursor:default}
.browser-transport .scrub{flex:1;min-width:50px}.browser-transport .volume{width:64px;flex:none}
.viewer-footer{flex:none;display:flex;align-items:center;justify-content:center;gap:9px;padding:3px 12px 10px;flex-wrap:wrap;min-height:32px;background:var(--media-bg)}
.compact-play{border:1px solid #ffffff19;border-radius:8px;color:#f6f7fa;background:#282c34;padding:6px 11px;font-size:12px;cursor:pointer}
.compact-play:hover{background:#373737}
.viewer-message{color:#a6a6a8;font-size:11px}
@media(max-width:650px){.viewer-bar{padding:0 5px}.viewer-actions{gap:0}.icon-button{width:29px;height:31px}.viewer-navigation{gap:0}.live-play{width:58px;min-width:58px;font-size:9px;padding:0 5px}.viewer-info{gap:12px}.browser-transport{gap:5px}.browser-transport .volume{width:46px}}
.decoder-install{display:flex;align-items:center;gap:8px;flex-wrap:wrap;justify-content:center;max-width:min(720px,100%);color:#e5e5e7}
.decoder-action:disabled,.decoder-manual:disabled,.decoder-zip button:disabled{opacity:.5;cursor:default}
.decoder-manual{border:0;background:transparent;color:#aebfdf;font-size:11px;cursor:pointer;padding:5px}
.decoder-zip{display:flex;align-items:center;gap:5px;flex-wrap:wrap;width:100%;padding:5px 8px;border:1px solid #ffffff19;border-radius:8px;background:#242830;color:#c6c6c8;font-size:11px}
.decoder-zip small{width:100%;font-size:11px}.decoder-zip input{min-width:0;flex:1;font:inherit;background:#14171c;color:#dce4f5;border:1px solid #ffffff19;border-radius:5px;padding:5px}
</style>
