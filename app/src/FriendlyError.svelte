<script lang="ts">
    export let message='';
    export let fallback='Не удалось выполнить действие.';
    // Keep a short, already actionable Russian error. Raw diagnostics stay available on demand.
    $: raw=String(message??'').trim();
    $: readable=raw.length<=140&&/[А-Яа-яЁё]/.test(raw)&&!/[\r\n]|[A-Z]:[\\/]|(?:https?:\/\/)|(?:stack trace|os error|sqlite|HRESULT|0x[0-9a-f]{6,})/i.test(raw);
</script>
{#if raw}
    <div class="friendly-error">
        <span role="alert">{readable?raw:fallback}</span>
        {#if !readable}<details><summary>Подробности</summary><p>{raw}</p></details>{/if}
    </div>
{/if}
<style>
.friendly-error{color:var(--danger);min-width:0;max-width:100%;font-size:12px;line-height:1.45;overflow-wrap:anywhere}
details{margin-top:3px;color:var(--text-secondary)}
summary{cursor:pointer;width:fit-content}
p{margin:4px 0;white-space:pre-wrap;max-height:120px;overflow:auto;user-select:text}
</style>
