<script>
  import { motion } from './player.js';
  export let active = false;
</script>

{#if active}
  <span aria-hidden="true" use:motion={{kind:'phone', active}}></span>
{:else}
  <slot />
{/if}

<style>
  span { display:inline-block; position:relative; width:18px; height:18px; flex:none; pointer-events:none; }
</style>
