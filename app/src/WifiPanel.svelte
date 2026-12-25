<script lang="ts">
  import AppleWifiDevices from './AppleWifiDevices.svelte';
  export let archive: string | null = null;
</script>
<section class="wifi-panel" aria-label="Приём по Wi-Fi">
  <header class="wifi-head"><h2>Приём по Wi-Fi</h2></header>
  <AppleWifiDevices {archive}/>
</section>
<style>
 .wifi-panel{padding:18px;max-width:560px;margin:12px auto;color:inherit;box-sizing:border-box}
 .wifi-head{display:flex;justify-content:space-between;align-items:center;gap:8px;flex-wrap:wrap;margin-bottom:12px}.wifi-head h2{font-size:20px;margin:0;font-weight:650}
 @media(max-width:600px){.wifi-panel{padding:8px;margin:4px auto}}
</style>