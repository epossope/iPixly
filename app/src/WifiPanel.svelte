<script lang="ts">
  import AppleWifiDevices from './AppleWifiDevices.svelte';
  import type {WifiStatus,WifiAction,WifiControl} from './wifiTransfer';
  export let visible=false;
  export let phoneMotion=false;
  export let archive: string | null = null;
  export let status:WifiStatus|null=null;
  export let action:WifiAction|null=null;
  export let unreachable=false;
  let panel:AppleWifiDevices;
  export function control(kind:WifiControl,id:string){return panel?.control(kind,id)??Promise.resolve(false)}
  export function requestCancel(id:string){panel?.requestCancel(id)}
</script>
<section class="wifi-panel" aria-label="Приём по Wi-Fi">
  <header class="wifi-head"><h2>Приём по Wi-Fi</h2></header>
  <AppleWifiDevices {archive} {visible} bind:phoneMotion bind:this={panel} bind:status bind:action bind:unreachable/>
</section>
<style>
 .wifi-panel{padding:18px;max-width:920px;margin:12px auto;color:inherit;box-sizing:border-box}
 .wifi-head{display:flex;justify-content:space-between;align-items:center;gap:8px;flex-wrap:wrap;margin-bottom:12px}.wifi-head h2{font-size:20px;margin:0;font-weight:650}
 @media(max-width:600px){.wifi-panel{padding:8px;margin:4px auto}}
</style>