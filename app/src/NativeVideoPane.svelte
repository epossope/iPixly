<script lang="ts">
    import {invoke} from '@tauri-apps/api/core';
    import {createEventDispatcher,onMount,tick} from 'svelte';
    export let media:{archivePath:string;assetId:number;relPath:string;browseSession?:number|null}|{previewRequest:string};
    export let registerStop:(stop:()=>void)=>()=>void=()=>()=>{};
    type Status={ready:boolean;paused:boolean;ended:boolean;position:number|null;duration:number|null;volume:number|null;error:string|null};
    type Rect={x:number;y:number;width:number;height:number};
    const dispatch=createEventDispatcher<{stop:'user'|'hidden'|'error'}>();
    let surface:HTMLDivElement;
    let status:Status={ready:false,paused:true,ended:false,position:null,duration:null,volume:null,error:null};
    let alive=true,started=false,opening=true,polling=false,actionBusy=false,seekDragging=false,volumeDragging=false,resizeBusy=false;
    let initialPlaybackHandled=false;
    let seekValue=0,volumeValue=70,lastAudible=70,request='',frame=0,lastRect='',error='';
    let observer:ResizeObserver|undefined,timer:ReturnType<typeof setInterval>|undefined,watchdog:ReturnType<typeof setTimeout>|undefined,autoTimer:ReturnType<typeof setTimeout>|undefined;
    const afterFrame=()=>new Promise<void>(resolve=>requestAnimationFrame(()=>resolve()));
    async function bounded<T>(work:Promise<T>,ms:number):Promise<T>{let timeout:ReturnType<typeof setTimeout>|undefined;try{return await Promise.race([work,new Promise<T>((_,reject)=>timeout=setTimeout(()=>reject(Error("timeout")),ms))])}finally{if(timeout)clearTimeout(timeout)}}
    function requestId(){return Array.from(crypto.getRandomValues(new Uint8Array(16)),b=>b.toString(16).padStart(2,'0')).join('')}
    function getRect():Rect|null{
        if(!surface?.isConnected||document.hidden)return null;
        const r=surface.getBoundingClientRect(),scale=window.devicePixelRatio||1;
        const left=Math.max(0,Math.ceil(r.left*scale)),top=Math.max(0,Math.ceil(r.top*scale));
        const right=Math.min(Math.floor(innerWidth*scale),Math.floor(r.right*scale)),bottom=Math.min(Math.floor(innerHeight*scale),Math.floor(r.bottom*scale));
        if(right-left<64||bottom-top<64)return null;
        return {x:left,y:top,width:right-left,height:bottom-top};
    }
    function closeNative(){
        if(!alive)return;alive=false;started=false;opening=false;
        if(watchdog)clearTimeout(watchdog);if(autoTimer)clearTimeout(autoTimer);
        if(timer)clearInterval(timer);
        if(frame)cancelAnimationFrame(frame);
        observer?.disconnect();
        if(request)void invoke('native_video_stop',{request}).catch(()=>{});
    }
    function exit(reason:'user'|'hidden'|'error'){if(!alive)return;closeNative();dispatch('stop',reason)}
    function apply(next:Status){
        status=next;
        if(!seekDragging&&next.position!=null&&Number.isFinite(next.position))seekValue=Math.max(0,next.position);
        if(!volumeDragging&&next.volume!=null&&Number.isFinite(next.volume)){volumeValue=Math.max(0,Math.min(100,next.volume));if(volumeValue>0)lastAudible=volumeValue;}
        if(next.error){error=next.error;exit('error');return}
        // The backend opens mpv paused until its child HWND is attached.
        // Exactly one startup play, after the actual ready event. Later user
        // pauses and EOF must remain untouched by status polling.
        if(next.ready&&watchdog){clearTimeout(watchdog);watchdog=undefined;}
        if(alive&&started&&next.ready&&!initialPlaybackHandled&&!document.hidden){
            initialPlaybackHandled=true;
            // Wait for the mounted surface and configured video output to settle, not just FILE_LOADED.
            if(next.paused&&!next.ended)autoTimer=setTimeout(()=>{autoTimer=undefined;if(alive&&started&&status.ready&&status.paused&&!status.ended&&!document.hidden)void action('play')},250);
        }
    }
    async function poll(){
        if(!alive||!started||polling)return;
        polling=true;
        try{const next=await bounded(invoke<Status>('native_video_status',{request}),3000);if(alive)apply(next)}
        catch{if(alive){error='Состояние встроенного плеера недоступно.';exit('error')}}
        finally{polling=false}
    }
    function scheduleResize(){
        if(!alive||frame||resizeBusy)return;
        frame=requestAnimationFrame(()=>{
            frame=0;const rect=getRect();if(!rect){exit('hidden');return}
            if(!started)return;
            const signature=JSON.stringify(rect);if(signature===lastRect)return;
            lastRect=signature;
            resizeBusy=true;void bounded(invoke('native_video_resize',{request,rect}),3500).catch(()=>{if(alive){error='Не удалось изменить размеры плеера.';exit('error')}}).finally(()=>{resizeBusy=false;if(alive)scheduleResize()});
        });
    }
    async function start(){
        await tick();await afterFrame();await afterFrame();if(!alive)return;
        const rect=getRect();if(!rect){exit('hidden');return}
        request=requestId();lastRect=JSON.stringify(rect);
        watchdog=setTimeout(()=>{if(alive&&!status.ready){error='Декодер не отвечает. Оригинал сохранён.';exit('error')}},15000);
        try{
            const next=await bounded(invoke<Status>('previewRequest' in media?'native_usb_video_open':'native_video_open',{...media,request,rect}),12000);
            if(!alive){void invoke('native_video_stop',{request}).catch(()=>{});return}
            started=true;opening=false;apply(next);
            if(alive){scheduleResize();timer=setInterval(()=>void poll(),250)}
        }catch{if(alive){error='Встроенный плеер не смог открыть видео. Оригинал сохранён.';exit('error')}}
    }
    async function action(action:'play'|'pause'|'seek'|'volume',number?:number){
        if(!alive||!started||actionBusy||!status.ready)return;
        if(action==='play'||action==='pause'){initialPlaybackHandled=true;if(autoTimer){clearTimeout(autoTimer);autoTimer=undefined}}
        actionBusy=true;
        try{await bounded(invoke('native_video_action',{request,action,number}),3000);if(alive)await poll()}
        catch{if(alive){error='Не удалось управлять встроенным плеером.';exit('error')}}
        finally{actionBusy=false}
    }
    function seek(){seekDragging=false;if(Number.isFinite(seekValue))void action('seek',Math.max(0,Math.min(status.duration??0,seekValue)))}
    function volume(){volumeDragging=false;if(Number.isFinite(volumeValue)){volumeValue=Math.max(0,Math.min(100,volumeValue));if(volumeValue>0)lastAudible=volumeValue;void action('volume',volumeValue)}}
    function mute(){if(volumeValue>0){lastAudible=volumeValue;volumeValue=0}else volumeValue=lastAudible||70;volume()}
    function fraction(value:number,max:number){return max>0?Math.max(0,Math.min(100,100*value/max)):0}
    function time(value:number|null){if(value===null||!Number.isFinite(value))return '—';const seconds=Math.max(0,Math.floor(value));return Math.floor(seconds/60)+':'+String(seconds%60).padStart(2,'0')}
    onMount(()=>{
        const unregister=registerStop(closeNative);
        observer=new ResizeObserver(scheduleResize);observer.observe(surface);
        const visibility=()=>{if(document.hidden)exit('hidden')};
        document.addEventListener('visibilitychange',visibility);
        window.addEventListener('resize',scheduleResize);
        void start();
        return()=>{document.removeEventListener('visibilitychange',visibility);window.removeEventListener('resize',scheduleResize);closeNative();unregister()};
    });
</script>

<div class="native-pane">
    <div class="native-surface" bind:this={surface} aria-label="Изображение встроенного плеера">
        {#if opening}<p role="status">Открываем видео…</p>{:else if error}<p role="alert">{error}</p>{:else if !status.ready}<p role="status">Подготовка…</p>{/if}
    </div>
    <div class="native-controls" role="group" aria-label="Управление видео">
        <button type="button" class="transport-button" disabled={!status.ready||actionBusy||!!error} on:click={()=>action(status.paused||status.ended?'play':'pause')} aria-label={status.paused||status.ended?'Воспроизвести':'Пауза'} title={status.paused||status.ended?'Воспроизвести':'Пауза'}><svg viewBox="0 0 24 24" aria-hidden="true">{#if status.paused||status.ended}<path d="m8 5 12 7-12 7Z" fill="currentColor" stroke="none"/>{:else}<path d="M9 5v14M15 5v14" stroke-width="3.3"/>{/if}</svg></button>
        <span class="native-time">{time(status.position)}</span>
        <input class="scrub" type="range" min="0" max={status.duration??0} step="0.1" bind:value={seekValue} style={'--progress:'+fraction(seekValue,status.duration??0)+'%'} on:pointerdown={()=>seekDragging=true} on:pointercancel={()=>seekDragging=false} on:change={seek} disabled={!status.ready||!status.duration||!!error} aria-label="Позиция видео"/>
        <span class="native-time">{time(status.duration)}</span>
        <button type="button" class="transport-button speaker" disabled={!status.ready||actionBusy||!!error} on:click={mute} aria-label={volumeValue<=0?'Включить звук':'Выключить звук'} title={volumeValue<=0?'Включить звук':'Выключить звук'}><svg viewBox="0 0 24 24" aria-hidden="true"><path d="M4 10v4h3l5 4V6l-5 4Z"/>{#if volumeValue<=0}<path d="m16 9 5 6m0-6-5 6"/>{:else}<path d="M15 9.2a4 4 0 0 1 0 5.6m2.5-8.2a7.7 7.7 0 0 1 0 10.8"/>{/if}</svg></button>
        <input class="volume" type="range" min="0" max="100" step="1" bind:value={volumeValue} style={'--progress:'+volumeValue+'%'} on:pointerdown={()=>volumeDragging=true} on:pointercancel={()=>volumeDragging=false} on:change={volume} disabled={!status.ready||!!error} aria-label="Громкость"/>
    </div>
</div>
<style>
.native-pane{width:100%;height:100%;min-width:0;min-height:0;display:flex;flex-direction:column;gap:0;overflow:hidden}
.native-surface{flex:1;min-height:64px;display:grid;place-items:center;text-align:center;background:#101010;color:#a0a0a2;border-radius:2px;overflow:hidden}
.native-surface p{padding:14px;font-size:13px}
.native-controls{flex:none;width:min(690px,calc(100% - 12px));height:42px;display:flex;align-items:center;gap:9px;align-self:center;padding:0 6px 5px;color:#c6c6c8}
.transport-button{display:grid;place-items:center;width:31px;height:30px;border:0;padding:0;background:transparent;color:#dedee0;border-radius:7px;cursor:pointer;flex:none}
.transport-button svg{width:18px;height:18px;fill:none;stroke:currentColor;stroke-width:1.65;stroke-linecap:round;stroke-linejoin:round}
.transport-button:hover:not(:disabled){background:#ffffff0e;color:#fff}.transport-button:disabled{opacity:.28;cursor:default}
.native-time{font-variant-numeric:tabular-nums;font-size:11px;min-width:29px;text-align:center;color:#b0b0b3}
.native-controls input{appearance:none;height:4px;margin:0;border:0;border-radius:5px;outline-offset:5px;background:linear-gradient(to right,#d1d1d2 0 var(--progress),#454548 var(--progress) 100%);cursor:pointer}
.native-controls input::-webkit-slider-thumb{appearance:none;background:#e5e5e7;width:10px;height:10px;border:0;border-radius:50%}
.native-controls input:disabled{opacity:.35;cursor:default}.native-controls .scrub{flex:1;min-width:50px}.native-controls .volume{width:64px;flex:none}
@media(max-width:650px){.native-controls{gap:5px}.native-controls .volume{width:46px}}
</style>
