<script>
  import { motion } from './player.js';
  export let halted=false;
</script>
<div class="update-pixi">
  <span aria-hidden="true" use:motion={{kind:'about', halted}}></span>
</div>
<style>
 .update-pixi{display:flex;justify-content:center;margin:0 auto;max-width:170px;pointer-events:none}
 span{display:block;position:relative;width:min(140px,40vw,25vh);aspect-ratio:1}
</style>
