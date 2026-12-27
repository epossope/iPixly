<script>
  import { onMount } from 'svelte';
  import { firstVisit, motion } from './player.js';
  let visible = false;
  onMount(() => {
    function check() {
      if (document.hidden) return;
      document.removeEventListener('visibilitychange', check);
      visible = firstVisit();
    }
    document.addEventListener('visibilitychange', check);
    check();
    return () => document.removeEventListener('visibilitychange', check);
  });
</script>

{#if visible}
  <span use:motion={{kind:'welcome'}} aria-hidden="true"></span>
{/if}

<style>
  span { position:relative; display:block; width:min(135px,28vh); aspect-ratio:1; margin:0 auto; pointer-events:none; }
</style>
