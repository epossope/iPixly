// No selection is changed on pointerdown: native clicks, keyboard use and
// checkbox labels retain their behaviour. Once movement crosses the threshold,
// the gesture applies one selection direction to distinct eligible IDs and consumes its trailing click.
type Options={enabled:boolean;isSelected:(id:string)=>boolean;setSelected:(id:string,selected:boolean)=>void};
export function dragSelect(node:HTMLElement,initial:Options){
    let options=initial;
    let run:{pointer:number;x:number;y:number;lastX:number;lastY:number;first:string;select:boolean;dragged:boolean;seen:Set<string>}|null=null;
    let frame=0,suppressUntil=0;
    const hit=(x:number,y:number)=>{
        const el=document.elementFromPoint(x,y)?.closest<HTMLElement>('[data-drag-select]');
        return el&&node.contains(el)?el.dataset.dragSelect||null:null;
    };
    function apply(id:string|null){
        if(!run||!id||run.seen.has(id))return;
        run.seen.add(id);if(options.isSelected(id)!==run.select)options.setSelected(id,run.select);
    }
    function sample(x:number,y:number){
        if(!run)return;
        const dx=x-run.lastX,dy=y-run.lastY;
        // Intermediate samples avoid skipping narrow tiles on fast movement.
        const n=Math.max(1,Math.min(256,Math.ceil(Math.hypot(dx,dy)/8)));
        for(let i=1;i<=n;i++)apply(hit(run.lastX+dx*i/n,run.lastY+dy*i/n));
        run.lastX=x;run.lastY=y;
    }
    function stop(blockClick=true){
        const old=run;run=null;if(frame)cancelAnimationFrame(frame);frame=0;
        if(!old)return;
        if(old.dragged&&blockClick)suppressUntil=performance.now()+500;
        if(node.hasPointerCapture(old.pointer))node.releasePointerCapture(old.pointer);
    }
    function tick(){
        frame=0;if(!run?.dragged||!options.enabled)return;
        const box=node.getBoundingClientRect(),x=run.lastX,y=run.lastY;
        // Auto-scroll only while pointer is over the scrollable selection area.
        if(x>=box.left&&x<=box.right&&y>=box.top&&y<=box.bottom){
            const edge=Math.min(44,box.height/4);
            const speed=y<box.top+edge?-Math.ceil(16*(box.top+edge-y)/edge):y>box.bottom-edge?Math.ceil(16*(y-box.bottom+edge)/edge):0;
            if(speed){node.scrollTop+=speed;apply(hit(x,y))}
        }
        frame=requestAnimationFrame(tick);
    }
    function down(e:PointerEvent){
        if(!options.enabled||e.pointerType!=='mouse'||!e.isPrimary||e.button!==0||e.ctrlKey||e.shiftKey||e.altKey||e.metaKey)return;
        const first=hit(e.clientX,e.clientY);if(!first)return;
        run={pointer:e.pointerId,x:e.clientX,y:e.clientY,lastX:e.clientX,lastY:e.clientY,first,select:!options.isSelected(first),dragged:false,seen:new Set()};
    }
    function move(e:PointerEvent){
        if(!run||e.pointerId!==run.pointer)return;
        if(!options.enabled||!(e.buttons&1)){stop();return}
        if(!run.dragged){
            if(Math.hypot(e.clientX-run.x,e.clientY-run.y)<5)return;
            run.dragged=true;apply(run.first);
            try{node.setPointerCapture(e.pointerId)}catch{}
            frame=requestAnimationFrame(tick);
        }
        e.preventDefault();sample(e.clientX,e.clientY);
    }
    function up(e:PointerEvent){
        if(e.pointerId!==run?.pointer)return;
        if(run.dragged)sample(e.clientX,e.clientY);
        stop();
    }
    function cancel(e:PointerEvent){if(e.pointerId===run?.pointer)stop()}
    function clear(){suppressUntil=0;stop(false)}
    function click(e:MouseEvent){
        if(e.detail!==0&&performance.now()<suppressUntil){suppressUntil=0;e.preventDefault();e.stopImmediatePropagation()}
    }
    function selectStart(e:Event){if(run)e.preventDefault()}
    function blur(){stop()}
    function scroll(){if(run?.dragged)apply(hit(run.lastX,run.lastY))}
    node.addEventListener('pointerdown',down);node.addEventListener('lostpointercapture',cancel);
    node.addEventListener('selectstart',selectStart);node.addEventListener('dragstart',selectStart);
    node.addEventListener('scroll',scroll,{passive:true});
    window.addEventListener('pointerdown',clear,true);window.addEventListener('pointermove',move,{capture:true,passive:false});
    window.addEventListener('pointerup',up,true);window.addEventListener('pointercancel',cancel,true);
    window.addEventListener('click',click,true);window.addEventListener('blur',blur);
    return{
        update(next:Options){options=next;if(!options.enabled)stop()},
        destroy(){stop(false);node.removeEventListener('pointerdown',down);node.removeEventListener('lostpointercapture',cancel);node.removeEventListener('selectstart',selectStart);node.removeEventListener('dragstart',selectStart);node.removeEventListener('scroll',scroll);
            window.removeEventListener('pointerdown',clear,true);window.removeEventListener('pointermove',move,true);window.removeEventListener('pointerup',up,true);window.removeEventListener('pointercancel',cancel,true);window.removeEventListener('click',click,true);window.removeEventListener('blur',blur)}
    };
}
