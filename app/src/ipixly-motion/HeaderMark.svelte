<script>
  import { motion } from './player.js';
  export let active = false;
  export let halted = false;
</script>

<span aria-hidden="true" use:motion={{kind:'header', active, halted}}></span>

<style>
  span { display:block; width:100%; height:100%; position:relative; pointer-events:none; }
</style>
