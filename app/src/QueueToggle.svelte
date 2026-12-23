<script lang="ts">
    import {createEventDispatcher} from 'svelte';
    import {queueActionLabel,type QueueAction} from './queueStatus';
    export let action:QueueAction='none';
    export let busy=false;
    export let disabled=false;
    export let alwaysVisible=false;
    const dispatch=createEventDispatcher<{toggle:QueueAction}>();
    $: label=busy?'Обновляем очередь':queueActionLabel(action);
    function toggle(){if(!busy&&!disabled&&action!=='none')dispatch('toggle',action)}
</script>
{#if action!=='none'||busy||alwaysVisible}
    <button type="button" class="queue-toggle" class:resume={action==='resume'} disabled={busy||disabled||action==='none'}
        aria-label={label} title={label} aria-busy={busy} on:click={toggle}>
        {#if busy}<span class="spinner" aria-hidden="true"></span>
        {:else if action==='resume'||action==='none'}<svg viewBox="0 0 24 24" aria-hidden="true"><path d="m8 5 12 7-12 7Z" fill="currentColor" stroke="none"/></svg>
        {:else}<svg viewBox="0 0 24 24" aria-hidden="true"><path d="M9 5v14M15 5v14" stroke-width="2.8"/></svg>{/if}
    </button>
{/if}
<style>
.queue-toggle{width:26px;height:26px;display:grid;place-items:center;flex:none;border:1px solid var(--border);border-radius:7px;color:var(--text-primary);background:var(--bg-grid);padding:0;cursor:pointer}
.queue-toggle.resume{color:var(--warning);background:var(--warning-bg);border-color:var(--warning-border)}
.queue-toggle:hover:not(:disabled){background:var(--hover);color:var(--text-primary)}.queue-toggle:disabled{opacity:.5;cursor:default}
.queue-toggle svg{width:17px;height:17px;fill:none;stroke:currentColor;stroke-linecap:round;stroke-linejoin:round}
.spinner{width:13px;height:13px;border:1.5px solid var(--border);border-top-color:var(--text-primary);border-radius:50%;animation:turn .8s linear infinite}
@keyframes turn{to{transform:rotate(360deg)}}
@media(prefers-reduced-motion:reduce){.spinner{animation:none;border-top-color:var(--text-secondary)}}
</style>
