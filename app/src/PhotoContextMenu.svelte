<script lang="ts">
    import {createEventDispatcher,onMount,tick} from 'svelte';
    export let x:number;
    export let y:number;
    export let actions:{id:string;label:string;disabled?:boolean}[]=[];
    const dispatch=createEventDispatcher();
    let panel:HTMLDivElement,left=0,top=0,ready=false;
    function position(){if(!panel)return;const r=panel.getBoundingClientRect();left=Math.max(6,Math.min(x,innerWidth-r.width-6));top=Math.max(6,Math.min(y,innerHeight-r.height-6));ready=true}
    function buttons(){return Array.from(panel.querySelectorAll<HTMLButtonElement>('button:not(:disabled)'))}
    function outside(e:PointerEvent){if(panel&&!panel.contains(e.target as Node))dispatch('dismiss',false)}
    function key(e:KeyboardEvent){
        if(e.key==='Escape'||e.key==='Tab'){e.preventDefault();dispatch('dismiss',true);return}
        const rows=buttons();if(!rows.length)return;
        const i=rows.indexOf(document.activeElement as HTMLButtonElement);
        if(['ArrowDown','ArrowUp','Home','End'].includes(e.key)){e.preventDefault();rows[e.key==='Home'?0:e.key==='End'?rows.length-1:e.key==='ArrowDown'?(i+1)%rows.length:(i+rows.length-1)%rows.length].focus()}
    }
    onMount(()=>{void tick().then(()=>{if(panel){position();buttons()[0]?.focus()}})});
    $: if(panel){x;y;void tick().then(position)}
</script>
<svelte:window on:pointerdown={outside} on:resize={position} on:blur={()=>dispatch('dismiss',false)}/>
<div class="photo-context" role="menu" aria-label="Действия с файлом" bind:this={panel} style:left={left+'px'} style:top={top+'px'} style:visibility={ready?'visible':'hidden'} on:keydown={key} tabindex="-1">
    {#each actions as action(action.id)}
        <button type="button" role="menuitem" class:danger={action.id==='delete'} disabled={action.disabled} on:click={()=>dispatch('choose',action.id)}>{action.label}</button>
    {/each}
</div>
<style>
.photo-context{position:fixed;z-index:1150;min-width:220px;max-width:calc(100vw - 12px);padding:5px;background:var(--glass-solid);border:1px solid var(--border);border-radius:12px;box-shadow:var(--shadow);color:var(--text-primary)}
button{display:block;width:100%;text-align:left;border:0;background:transparent;color:inherit;font:inherit;font-size:13px;padding:10px 12px;border-radius:7px;cursor:pointer}button:hover,button:focus-visible{background:var(--bg-grid);outline:1px solid var(--accent)}button:disabled{opacity:.45;cursor:default}button.danger{color:var(--danger)}
@supports(backdrop-filter:blur(10px)){.photo-context{background:var(--glass);backdrop-filter:blur(12px)}}
@media(prefers-reduced-transparency:reduce),(forced-colors:active){.photo-context{background:var(--glass-solid);backdrop-filter:none}}
</style>