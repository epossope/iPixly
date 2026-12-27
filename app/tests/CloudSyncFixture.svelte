<script lang="ts">
  import CloudSyncCard from '../src/CloudSyncCard.svelte';
  import type {CloudSyncTarget,CloudSyncStatus,CloudSyncAction,CloudSyncActionKind} from '../src/cloudSync';
  let enabled=false,selectedArchive:string|null='Z:/Synthetic Archive',unreachable=false,pending:CloudSyncActionKind|null=null;
  const scope={binding_token:'a'.repeat(64),epoch:1};
  let target:CloudSyncTarget|null={scope,archive:'Z:/Synthetic Archive',device_label:'iPhone Test'};
  let status:CloudSyncStatus|null={scope,phase:'disconnected',session:'none',enabled:false,paused:false,active:false,pause_pending:false,progress:null};
  const mock={calls:[] as CloudSyncAction[],delay:0,fail:false,
    set(patch:any){if('enabled'in patch)enabled=patch.enabled;if('selectedArchive'in patch)selectedArchive=patch.selectedArchive;if('target'in patch)target=patch.target;if('status'in patch)status=patch.status;if('unreachable'in patch)unreachable=patch.unreachable;if('pending'in patch)pending=patch.pending},
    scope
  };
  (window as any).__cloudFixture=mock;
  async function action(a:CloudSyncAction){mock.calls.push(structuredClone(a));if(mock.delay)await new Promise(r=>setTimeout(r,mock.delay));if(mock.fail)throw Error('Synthetic error; not displayed')}
</script>
<main class="fixture">
  <h2>Приём по Wi-Fi</h2>
  <CloudSyncCard featureEnabled={enabled} {selectedArchive} {target} {status} {unreachable} actionPending={pending} onAction={action}/>
</main>
<style>
.fixture{max-width:920px;margin:24px auto;padding:0 18px;height:calc(100% - 48px);overflow:auto}
h2{font-size:20px;margin:0 0 12px;font-weight:650}
@media(max-width:680px){.fixture{padding:0 12px;margin:12px auto;height:calc(100% - 24px)}}
</style>
