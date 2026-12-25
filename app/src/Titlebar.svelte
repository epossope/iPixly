<script lang="ts">
    import {onMount} from 'svelte';
    import {getCurrentWindow} from '@tauri-apps/api/window';
    let appWindow:ReturnType<typeof getCurrentWindow>|null=null;
    let maximized=false,disposed=false,busy=false;
    async function refresh(){try{const value=await appWindow?.isMaximized();if(!disposed&&typeof value==='boolean')maximized=value}catch{}}
    async function action(kind:'minimize'|'maximize'|'close'){
        if(!appWindow||busy)return;busy=true;
        try{if(kind==='minimize')await appWindow.minimize();else if(kind==='maximize'){await appWindow.toggleMaximize();await refresh()}else await appWindow.close()}
        catch{/* The native window manager may reject an operation while closing. */}
        finally{busy=false}
    }
    onMount(()=>{
        try{appWindow=getCurrentWindow();void refresh()}catch{}
        window.addEventListener('resize',refresh);
        return()=>{disposed=true;window.removeEventListener('resize',refresh)}
    });
</script>
<!-- Tauri 2.13.1 deep regions include descendants, but native clickable controls block drag. -->
<div class="window-titlebar" data-tauri-drag-region="deep">
    <slot name="brand"/>
    <div class="title-queue"><slot/></div>
    <div class="window-drag" data-tauri-drag-region aria-label="Переместить окно"></div>
    <div class="window-controls" data-tauri-drag-region="false" role="group" aria-label="Управление окном">
        <button type="button" title="Свернуть окно" aria-label="Свернуть окно" on:click={()=>action('minimize')}><svg viewBox="0 0 16 16" fill="none" stroke="currentColor" aria-hidden="true"><path d="M3 8.5h10"/></svg></button>
        <button type="button" title={maximized?'Восстановить окно':'Развернуть окно'} aria-label={maximized?'Восстановить окно':'Развернуть окно'} on:click={()=>action('maximize')}><svg viewBox="0 0 16 16" fill="none" stroke="currentColor" aria-hidden="true">{#if maximized}<path d="M5.5 4V2.5h8v8h-2M3 5h8v8H3z"/>{:else}<rect x="3" y="3" width="10" height="10"/>{/if}</svg></button>
        <button type="button" class="window-close" title="Закрыть окно" aria-label="Закрыть окно" on:click={()=>action('close')}><svg viewBox="0 0 16 16" fill="none" stroke="currentColor" aria-hidden="true"><path d="m3.5 3.5 9 9m0-9-9 9"/></svg></button>
    </div>
</div>
<style>
.window-titlebar{height:var(--titlebar-height);flex:none;display:flex;align-items:stretch;background:var(--glass-solid);border-bottom:1px solid var(--border);user-select:none;position:relative;z-index:1500}
.window-drag{flex:1;min-width:38px;align-self:stretch}.title-queue{display:flex;align-items:stretch;min-width:0;flex:0 1 660px;max-width:100%}
.window-controls{display:flex;align-items:stretch}
.window-controls button{width:43px;display:grid;place-items:center;color:var(--text-secondary);background:transparent;border:0;border-radius:0;cursor:default;padding:0}
.window-controls svg{width:15px;height:15px;pointer-events:none}
.window-controls button:hover{background:var(--hover);color:var(--text-primary)}.window-controls button.window-close:hover{background:#b82325;color:white}
.window-controls button:focus-visible{outline-offset:-3px}
@supports(backdrop-filter:blur(10px)){.window-titlebar{background:var(--glass);backdrop-filter:blur(12px) saturate(1.08)}}
@media(prefers-reduced-transparency:reduce),(forced-colors:active){.window-titlebar{background:var(--glass-solid);backdrop-filter:none}}
</style>