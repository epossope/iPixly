<script lang="ts">
  import { onMount, onDestroy, createEventDispatcher } from 'svelte';
  import { invoke } from '@tauri-apps/api/core';
  import { listen } from '@tauri-apps/api/event';
  import { planConnection, type LanInterface } from './wifi-connect';
  export let archive: string | null = null;
  type Status = {active:boolean;starting:boolean;accepting_offers?:boolean;transferring?:boolean;address:string|null;pin:string|null;expires_seconds:number;accepted_files?:number;received_files?:number;received_bytes?:number;failed_files?:number;error: string|null;discovery:string};
  let status:Status|null=null;
  $: draining=!!status?.active&&status.accepting_offers===false&&status.transferring===true;
  let interfaces:LanInterface[]=[];
  let selectedIp='';
  let needsChoice=false;
  let error='';
  let busy=false;
  let checkingNetwork=false;
  let networkNote='';
  let refreshBusy=false;
  let timer:ReturnType<typeof setInterval>;
  let unlisten:()=>void=()=>{};
  let unlistenApple:()=>void=()=>{};
  let disposed=false;
  let lastAttention='';
  // Experimental Apple Wi-Fi route is a diagnostic, independent of LocalSend.
  // No discovery, consent, or network probe until the corresponding explicit click.
  type AppleDiscovery={usb_count:number;network_count:number;both_count:number;ambiguous_count:number};
  type AppleArm={armed:boolean;expires_in_seconds:number};
  type AppleProof={paired_tls:boolean;encrypted_afc:boolean;dcim_directory:boolean};
  let appleDiscovery:AppleDiscovery|null=null,appleProof:AppleProof|null=null;
  let appleBusy:''|'discover'|'arm'|'probe'|'cancel'='',appleError='',appleNote='';
  let appleDeadline=0,appleNow=Date.now(),appleGeneration=0;
  $: appleRemaining=Math.max(0,Math.ceil((appleDeadline-appleNow)/1000));
  $: appleArmed=appleDeadline>0&&appleRemaining>0;
  function appleErrorText(e:unknown,fallback:string){
    const reasons:Record<string,string>={
      'Проводное подключение не отключено':'Отсоедините USB-кабель и повторите проверку.',
      'Disconnect the selected iPhone cable manually first':'Отсоедините USB-кабель и повторите проверку.',
      'Approved iPhone not visible over Wi-Fi':'iPhone не найден. Проверьте, виден ли он в Apple Devices без кабеля.',
      'Apple Wi-Fi proxy connection refused':'Apple Devices не разрешило соединение по Wi-Fi.',
      'No existing Apple trust record':'Подключите iPhone кабелем и подтвердите доверие.',
      'Apple AFC over Wi-Fi is not encrypted':'Безопасное соединение не подтверждено.',
      'Encrypted Apple lockdown session required':'Безопасное соединение не подтверждено.',
      'Paired TLS timed out':'Не удалось подключиться вовремя. Повторите проверку.',
      'Authenticated iPhone identity mismatch':'Подключилось другое устройство. Проверка остановлена.',
      'Ambiguous Apple Devices network connection':'Найдено несколько устройств. Оставьте нужный iPhone.',
      'DCIM is not an ordinary directory':'Доступ к фотографиям не подтверждён.'
    };
    return reasons[String(e)]??fallback;
  }
  function receiveError(e:unknown){
    const message=String(e).toLowerCase();
    if(message.includes('archive')||message.includes('архив'))return 'Проверьте выбранную папку медиатеки.';
    if(message.includes('port')||message.includes('порт')||message.includes('address already'))return 'Приём уже занят. Закройте другое приложение и повторите.';
    if(message.includes('network')||message.includes('сеть')||message.includes('сетев'))return 'Проверьте подключение к домашней сети.';
    return 'Не удалось запустить приём. Проверьте сеть и повторите.';
  }
  async function discoverApple(){
    if(appleBusy||appleArmed)return;
    appleBusy='discover';appleError='';appleNote='';appleProof=null;appleDiscovery=null;
    const generation=++appleGeneration;
    try{
      const result=await invoke<AppleDiscovery>('wifi_apple_discover');
      if(!disposed&&generation===appleGeneration)appleDiscovery=result;
    }catch(e){if(!disposed&&generation===appleGeneration)appleError=appleErrorText(e,'Поиск Apple Wi-Fi недоступен. Проверьте Apple Devices и подключение.')}
    finally{if(generation===appleGeneration)appleBusy=''}
  }
  async function armApple(){
    if(appleBusy||appleArmed||!appleDiscovery||!archive)return;
    appleBusy='arm';appleError='';appleNote='';appleProof=null;appleDeadline=0;
    const generation=++appleGeneration;
    try{
      const result=await invoke<AppleArm>('wifi_apple_arm');
      if(disposed||generation!==appleGeneration)return;
      if(!result.armed){appleNote='Подготовка отменена. Проверка не запускалась.';return}
      appleNow=Date.now();appleDeadline=appleNow+Math.max(0,Math.min(300,result.expires_in_seconds))*1000;
      appleNote='Отсоедините USB-кабель и нажмите «Проверить» (до 30 секунд).';
    }catch(e){if(!disposed&&generation===appleGeneration)appleError=appleErrorText(e,'Подготовка не выполнена. Подключите USB, завершите сканирование iPixly и приостановите импорт.')}
    finally{if(generation===appleGeneration)appleBusy=''}
  }
  async function probeApple(){
    if(appleBusy||!appleArmed)return;
    appleBusy='probe';appleError='';appleNote='Ищем iPhone…';appleProof=null;
    const generation=++appleGeneration;
    // The backend consumes the one-use authorization even if the test fails.
    appleDeadline=0;
    try{
      const result=await invoke<AppleProof>('wifi_apple_probe_selected');
      if(disposed||generation!==appleGeneration)return;
      appleProof=result;
      appleNote=result.paired_tls&&result.encrypted_afc&&result.dcim_directory
        ?'Связь подтверждена. Передача пока недоступна.'
        :'Связь не подтверждена.';
    }catch(e){if(!disposed&&generation===appleGeneration){appleNote='';appleError=appleErrorText(e,'Проверка не прошла. Убедитесь, что кабель отключён, iPhone и ПК в одной локальной сети, и повторите подготовку.')}}
    finally{if(generation===appleGeneration)appleBusy=''}
  }
  async function cancelApple(){
    if(appleBusy&&appleBusy!=='probe'&&appleBusy!=='arm')return;
    const generation=++appleGeneration;
    appleBusy='cancel';appleError='';appleNote='';appleDeadline=0;appleProof=null;
    try{await invoke('wifi_apple_cancel');if(!disposed&&generation===appleGeneration)appleNote='Проверка отменена.'}
    catch(e){if(!disposed&&generation===appleGeneration)appleError=appleErrorText(e,'Не удалось подтвердить отмену. Разрешение ограничено пятью минутами.')}
    finally{if(generation===appleGeneration)appleBusy=''}
  }
  const dispatch=createEventDispatcher();
  async function refresh(){
    if(refreshBusy)return;refreshBusy=true;
    try {
      const wasActive=status?.active;
      status=await invoke<Status>('localsend_status');
      if(disposed)return;
      if(wasActive&&!status.active){selectedIp='';needsChoice=false;interfaces=[];}
      const attention={active:status.active,starting:status.starting,offer:false};
      const next=JSON.stringify(attention);if(next!==lastAttention){lastAttention=next;dispatch('attention',attention);}
    }catch(e){error=receiveError(e)}finally{refreshBusy=false}
  }
  onMount(()=>{
    // Read-only IPC status. No adapter lookup or listener on navigation/mount.
    void refresh();timer=setInterval(()=>{appleNow=Date.now();void refresh()},1000);
    void listen('import:localsend',()=>{dispatch('refresh');void refresh()}).then(fn=>{if(disposed)fn();else unlisten=fn;});
    void listen<string>('wifi-apple:stage',({payload})=>{
      if(disposed||appleBusy!=='probe')return;
      const stages:Record<string,string>={
        waiting_usb:'Ждём отключения USB…',
        waiting_network:'Ищем iPhone по Wi-Fi…',
        verifying:'Проверяем защищённое соединение…',
        checking_afc:'Проверяем доступ к фотографиям…'
      };
      if(Object.hasOwn(stages,payload))appleNote=stages[payload];
    }).then(fn=>{if(disposed)fn();else unlistenApple=fn;});
  });
  onDestroy(()=>{disposed=true;clearInterval(timer);unlisten();unlistenApple();});
  async function connect(){
    if(busy||!archive||status?.active||status?.starting)return;
    busy=true;error='';const selectedArchive=archive;
    try {
      // Only a click triggers local adapter enumeration. Native commands verify
      // the selected private hardware interface again; this click arms PIN-only receive.
      checkingNetwork=true;networkNote='Проверяем домашнюю сеть…';
      const deadline=Date.now()+30000;
      let plan:ReturnType<typeof planConnection>={kind:'unavailable',message:'Не найден подходящий Wi-Fi или Ethernet. Подключите ПК к домашней сети и повторите.'};
      // A newly connected adapter may not yet have a usable private IPv4.
      // Retry enumeration only, never start a second listener automatically.
      do{
        try{
          let deadlineTimer:ReturnType<typeof setTimeout>|undefined;
          const fresh=await Promise.race([
            invoke<LanInterface[]>('localsend_interfaces'),
            new Promise<never>((_,reject)=>{deadlineTimer=setTimeout(()=>reject(new Error('Истекло время поиска сети')),Math.max(0,deadline-Date.now()))})
          ]).finally(()=>{if(deadlineTimer)clearTimeout(deadlineTimer)});
          if(disposed||archive!==selectedArchive)throw new Error('Архив изменился. Повторите подключение.');
          plan=planConnection(fresh,selectedIp,null,true);
        }catch(e){if(disposed||archive!==selectedArchive)throw e;}
        if(plan.kind!=='unavailable'||Date.now()>=deadline)break;
        await new Promise(r=>setTimeout(r,Math.min(1000,Math.max(0,deadline-Date.now()))));
        if(disposed||archive!==selectedArchive)throw new Error('Архив изменился. Повторите подключение.');
      }while(Date.now()<deadline);
      checkingNetwork=false;networkNote='';
      if(plan.kind==='choose'){interfaces=plan.options;selectedIp='';needsChoice=true;return;}
      if(plan.kind==='unavailable'){interfaces=[];selectedIp='';needsChoice=false;error=plan.message;return;}
      needsChoice=false;
      await invoke('localsend_start',{ip:plan.ip,announce:plan.announce});
      await refresh();
    }catch(e){error=receiveError(e)}finally{busy=false;checkingNetwork=false;networkNote=''}
  }
  async function call(command:string,args?:Record<string,unknown>){
    if(busy)return;busy=true;error='';
    try{await invoke(command,args);await refresh()}catch(e){error=receiveError(e)}finally{busy=false}
  }
</script>
<section class="wifi-panel" aria-label="Приём по Wi-Fi">
  <header class="wifi-head"><h2>Приём по Wi-Fi</h2><span class:active={status?.active} class="badge"><i></i>{draining?'Завершаем':status?.active?'Готово':status?.starting?'Подключение':'Не подключено'}</span></header>
  <div class="hero">
    <div class="service-title"><svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.7" aria-hidden="true"><rect x="6" y="2" width="12" height="20" rx="3"/><path d="M10 4h4M10 19h4"/></svg><div><h3>LocalSend</h3><span>Фото и видео с iPhone</span></div></div>
    {#if status?.active}
      {#if draining}<p>Завершаем передачу. Не отключайте устройства.</p>
      {:else}<p>В LocalSend выберите файлы, отправьте в iPixly и введите PIN. Файлы сохранятся автоматически.</p>
        <div class="pin-box"><div><small>PIN</small><strong>{status.pin??'–'}</strong></div><small>До {Math.ceil(status.expires_seconds/60)} мин.</small></div>
        {#if status.discovery==='unavailable'}<p class="hint">Воспользуйтесь ручным подключением ниже.</p>{/if}
      {/if}
      <button class="stop" disabled={busy} on:click={()=>call('localsend_stop')}>Отключиться</button>
      {#if !draining&&status.address}<details class="advanced"><summary>Подключиться вручную</summary><p>В LocalSend: «Отправить» → ручная отправка. IP: <code>{status.address.split(':')[0]}</code>. Адрес: <code>{status.address}</code>. HTTPS, порт 53317.</p></details>{/if}
    {:else}
      <p>Установите бесплатный LocalSend на iPhone. Телефон и ПК должны быть в одной домашней сети.</p>
      {#if needsChoice}<label>Выберите домашнюю сеть<select bind:value={selectedIp} disabled={busy||status?.starting}><option value="" disabled>Выберите сеть</option>{#each interfaces as v}<option value={v.ip}>{v.label} · {v.ip}</option>{/each}</select></label>{/if}
      {#if !archive}<p class="hint">Сначала выберите папку медиатеки.</p>{/if}
      <button class="primary" disabled={!archive||busy||status?.starting||(needsChoice&&!selectedIp)} on:click={connect}>{busy||status?.starting?'Подключение…':'Подключиться'}</button>
      {#if checkingNetwork}<p class="hint" role="status">Проверяем сеть…</p>{/if}
      <p class="hint">Приём на 10 минут. На iPhone потребуется PIN.</p>
    {/if}
    {#if status && (status.accepted_files??0)>0}<div class="receive-progress" role="status"><strong>{status.transferring?'Принимаем файлы':(status.received_files??0)===(status.accepted_files??0)?'Файлы сохранены':'Передача завершена с ошибками'}</strong><progress aria-label="Принятые файлы" max={status.accepted_files??1} value={status.received_files??0}></progress><p>{status.received_files??0} из {status.accepted_files} файлов{#if status.failed_files} · Ошибок: {status.failed_files}{/if}</p></div>{/if}
    {#if !checkingNetwork&&!busy&&!status?.starting&&(error||status?.error)}<p class="error" role="alert">{error||receiveError(status?.error)}</p>{/if}
  </div>
  <details class="apple-diagnostic">
    <summary><span>Apple Devices</span><small>Проверка связи</small></summary>
    <p class="hint">Только проверка подключения. Передача по этому способу пока недоступна.</p>
    <ol class="apple-steps"><li>По USB включите показ iPhone по Wi-Fi в Apple Devices и нажмите «Применить».</li><li>В iPixly просканируйте iPhone, завершите или приостановите очередь.</li><li>Найдите iPhone, подготовьте проверку и отсоедините USB.</li></ol>
    <div class="apple-actions">
      <button type="button" disabled={!!appleBusy||appleArmed} on:click={discoverApple}>{appleBusy==='discover'?'Ищем…':'Найти iPhone'}</button>
      <button type="button" disabled={!!appleBusy||appleArmed||!archive||!appleDiscovery} on:click={armApple}>{appleBusy==='arm'?'Подготовка…':'Подготовить'}</button>
      <button type="button" class:primary={appleArmed} disabled={!!appleBusy||!appleArmed} on:click={probeApple}>{appleBusy==='probe'?'Проверяем…':'Проверить'}</button>
      {#if appleArmed||appleBusy==='probe'||appleBusy==='arm'||appleBusy==='cancel'}<button type="button" disabled={appleBusy==='cancel'} on:click={cancelApple}>Отмена</button>{/if}
    </div>
    {#if appleDiscovery}<p class="apple-counts" role="status">USB: {appleDiscovery.usb_count} · Wi-Fi: {appleDiscovery.network_count}{#if appleDiscovery.ambiguous_count} · Неоднозначно: {appleDiscovery.ambiguous_count}{/if}</p>{/if}
    {#if appleArmed}<p class="hint">Разрешение: {Math.floor(appleRemaining/60)}:{String(appleRemaining%60).padStart(2,'0')}</p>{:else if appleDeadline>0}<p class="hint">Время истекло. Подключите USB и подготовьте проверку снова.</p>{/if}
    {#if appleNote}<p class="apple-result" role="status">{appleNote}</p>{/if}
    {#if appleError}<p class="error" role="alert">{appleError}</p>{/if}
  </details>
  <details class="connection-help"><summary>Не получается подключиться?</summary><ul><li>Разрешите LocalSend доступ к локальной сети iPhone.</li><li>Проверьте домашнюю сеть и Allow LAN в VPN.</li><li>В Windows разрешите iPixly только в частной сети. Не отключайте брандмауэр.</li><li>За одну отправку: до 500 файлов, 16 ГБ на файл, 64 ГБ всего.</li></ul></details>
</section>
<style>
 .wifi-panel{padding:18px;max-width:560px;margin:12px auto;color:inherit;box-sizing:border-box}
 .wifi-head{display:flex;justify-content:space-between;align-items:center;gap:8px;flex-wrap:wrap;margin-bottom:12px}.wifi-head h2{font-size:20px;margin:0;font-weight:650}
 .wifi-panel p{margin:8px 0;overflow-wrap:anywhere;line-height:1.45;font-size:13px}.wifi-panel label{display:block;margin:10px 0}
 .badge{font-size:12px;color:var(--text-secondary);display:flex;align-items:center;gap:6px;white-space:nowrap}.badge i{width:7px;height:7px;border-radius:50%;background:var(--text-secondary)}.badge.active{color:var(--success)}.badge.active i{background:var(--success)}
 .hero,.apple-diagnostic{padding:16px;border:1px solid var(--border);border-radius:12px;background:var(--bg-secondary)}.service-title{display:flex;align-items:center;gap:10px}.service-title svg{width:28px;height:28px;color:var(--text-secondary)}.service-title h3{margin:0;font-size:16px}.service-title span{font-size:12px;color:var(--text-secondary)}
 .receive-progress{margin-top:12px;border-top:1px solid var(--border);padding-top:12px;font-size:13px}.receive-progress progress{display:block;width:100%;height:4px;margin-top:8px;accent-color:var(--accent-fill)}
 .wifi-panel select{display:block;width:100%;margin-top:6px;padding:8px;border:1px solid var(--border-strong);border-radius:8px;background:var(--bg-secondary);color:var(--text-primary);box-sizing:border-box}.wifi-panel select option{background:var(--bg-secondary);color:var(--text-primary)}
 .wifi-panel button{border:1px solid var(--border);border-radius:8px;padding:8px 12px;background:transparent;color:inherit;cursor:pointer;margin:4px 0;font-size:13px}.wifi-panel button.primary{background:var(--accent-fill);border-color:var(--accent-fill);color:#fff;font-weight:600}.wifi-panel button:disabled{opacity:.45;cursor:default}.wifi-panel button.stop{color:var(--danger)}.hint{color:var(--text-secondary);font-size:12px!important}.error{color:var(--danger)}
 .pin-box{display:flex;gap:12px;align-items:center;justify-content:space-between;flex-wrap:wrap;padding:10px 12px;background:var(--success-bg);border-radius:8px;margin:10px 0}.pin-box strong{font-size:25px;letter-spacing:3px;margin-left:10px}.pin-box small{color:var(--text-secondary)}
 details summary{cursor:pointer;color:var(--text-primary)}.advanced,.connection-help{margin-top:10px;font-size:12px;color:var(--text-secondary)}.advanced code{overflow-wrap:anywhere}.connection-help ul{padding-left:18px;line-height:1.5;margin:6px 0}
 .apple-diagnostic{margin:10px 0 0;font-size:12px;color:var(--text-secondary)}.apple-diagnostic summary span{font-weight:600;margin-right:8px}.apple-diagnostic summary small{font-size:12px;color:var(--text-secondary)}.apple-steps{margin:8px 0;padding-left:18px;line-height:1.45}.apple-steps li{margin:4px 0}.apple-actions{display:flex;flex-wrap:wrap;gap:6px}.apple-result{color:var(--text-primary)}
 @media(max-width:600px){.wifi-panel{padding:8px;margin:4px auto}.hero,.apple-diagnostic{padding:12px}}
</style>