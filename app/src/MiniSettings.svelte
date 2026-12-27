<script lang="ts">
    import {onMount} from 'svelte';
    import {invoke} from '@tauri-apps/api/core';

    type Startup = {enabled:boolean; available:boolean};
    let startup: Startup | null = null;
    let pending = false, error = '', disposed = false;

    onMount(() => {
        void invoke<Startup>('mini_startup').then(value => {
            if (!disposed) startup = value;
        }).catch(() => {
            if (!disposed) error = 'Автозапуск Windows недоступен.';
        });
        return () => { disposed = true; };
    });

    async function toggle() {
        if (!startup?.available || pending) return;
        pending = true;
        error = '';
        try {
            const value = await invoke<Startup>('mini_set_startup', {enabled:!startup.enabled});
            if (!disposed) startup = value;
        } catch {
            if (!disposed) error = 'Не удалось изменить автозапуск Windows.';
        } finally { pending = false; }
    }
</script>

<section aria-label="iPixly Mini">
    <h3>iPixly Mini</h3>
    <p>При закрытии окна импорт продолжается. Откройте iPixly из области уведомлений.</p>
    <button type="button" role="switch" aria-checked={startup?.enabled??false}
        disabled={pending||!startup?.available} on:click={toggle}>Запускать при входе в Windows</button>
    {#if error}<small role="status">{error}</small>
    {:else if startup&&!startup.available}<small>Автозапуск настроен для другой копии iPixly.</small>{/if}
</section>

<style>
    section{min-width:0;padding:10px 11px;border-radius:13px;background:var(--bg-secondary);border:1px solid var(--border)}
    h3{font-size:14px;margin:0 0 5px}
    p,small{font-size:12px;color:var(--text-secondary)}
    p{margin:0 0 9px}
    small{display:block;margin-top:6px}
    button{font:inherit;font-size:12px;color:inherit;background:var(--bg-grid);border:1px solid var(--border);border-radius:7px;padding:5px 8px}
    button:not(:disabled){cursor:pointer}
    button[aria-checked="true"]{color:var(--accent);border-color:var(--accent)}
    button:disabled{opacity:.55}
</style>
