export type CodecProbeResult = 'ok' | 'unsupported' | 'timeout';
export type CodecProbeResults = { h264: CodecProbeResult; hevc: CodecProbeResult };
type FrameVideo = HTMLVideoElement & { requestVideoFrameCallback?: (cb:(now:number, metadata:unknown)=>void)=>number; cancelVideoFrameCallback?: (id:number)=>void };

// Tests only two included synthetic 128×72 clips; never uses library files.
async function probe(url:string): Promise<CodecProbeResult> {
    return new Promise(resolve => {
        const video = document.createElement('video') as FrameVideo;
        video.muted = true;
        video.playsInline = true;
        video.preload = 'auto';
        video.style.cssText = 'position:fixed;width:1px;height:1px;opacity:0;pointer-events:none;left:-2px;top:-2px';
        document.body.appendChild(video);
        let done=false;
        let frameId:number|undefined;
        const finish=(status:CodecProbeResult)=>{
            if(done)return;
            done=true;clearTimeout(timer);
            if(frameId!==undefined)video.cancelVideoFrameCallback?.(frameId);
            video.pause();video.removeAttribute('src');video.load();video.remove();
            resolve(status);
        };
        const valid=()=>video.videoWidth>0 && video.videoHeight>0 && video.readyState>=2;
        const timer=window.setTimeout(()=>finish('timeout'),4500);
        video.onerror=()=>finish('unsupported');
        video.addEventListener('loadeddata',()=>{
            if(!valid()){finish('unsupported');return}
            if(!video.requestVideoFrameCallback){finish('ok');return}
            frameId=video.requestVideoFrameCallback(()=>finish(valid()?'ok':'unsupported'));
            void video.play().catch(()=>finish('unsupported'));
        },{once:true});
        video.src=url;
        video.load();
    });
}
export async function probeLocalVideoCodecs():Promise<CodecProbeResults>{
    // Sequential to avoid competing for platform decoder initialization.
    const base=import.meta.env.BASE_URL;
    const h264=await probe(base+'codec-test/h264.mp4');
    const hevc=await probe(base+'codec-test/hevc.mp4');
    return {h264,hevc};
}
