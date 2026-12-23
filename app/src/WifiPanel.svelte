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
    const message=String(e);
    const safeReasons:Record<string,string>={
      'Disconnect the selected iPhone cable manually first':'Сначала отсоедините USB-кабель этого iPhone.',
      'Approved iPhone not visible over Wi-Fi':'Apple Devices не обнаружил выбранный iPhone за 30 секунд. Если он исчезает из самого Apple Devices без кабеля, восстановите обнаружение на одной домашней сети. Проверьте Allow LAN в VPN; брандмауэр не отключайте. Для передачи используйте LocalSend.',
      'Apple Wi-Fi proxy connection refused':'Служба Apple не разрешила подключение к iPhone по Wi-Fi.',
      'No existing Apple trust record':'Не найдено сохранённое доверие iPhone к этому ПК. Подключите кабель и подтвердите доверие.',
      'Apple AFC over Wi-Fi is not encrypted':'iPhone не предложил шифрованный доступ к DCIM. Незащищённое соединение запрещено.',
      'Encrypted Apple lockdown session required':'iPhone не предложил обязательное шифрование сеанса. Проверка остановлена.',
      'Paired TLS timed out':'Не удалось установить защищённое соединение за отведённое время.',
      'Authenticated iPhone identity mismatch':'Устройство не совпало с выбранным доверенным iPhone. Подключение остановлено.',
      'Ambiguous Apple Devices network connection':'Найдено несколько совпадающих подключений; безопасно выбрать iPhone не удалось.',
      'DCIM is not an ordinary directory':'Защищённый доступ к папке DCIM не подтверждён.'
    };
    if(Object.hasOwn(safeReasons,message))return safeReasons[message];
    // Backend errors are sanitized Russian diagnostics; avoid exposing arbitrary
    // native exception strings or identifiers from unavailable/older builds.
    return /^[А-Яа-яЁё][А-Яа-яЁё0-9 .,;:!?()«»–—\-\/A-Za-z]+$/.test(message)&&message.length<=220?message:fallback;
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
      appleNote='Отсоедините USB‑кабель и нажмите «Проверить». Подождём обнаружения до 30 секунд.';
    }catch(e){if(!disposed&&generation===appleGeneration)appleError=appleErrorText(e,'Подготовка не выполнена. Подключите USB, завершите сканирование iPixly и приостановите импорт.')}
    finally{if(generation===appleGeneration)appleBusy=''}
  }
  async function probeApple(){
    if(appleBusy||!appleArmed)return;
    appleBusy='probe';appleError='';appleNote='Ждём обнаружения выбранного iPhone службой Apple Devices (до 30 секунд)…';appleProof=null;
    const generation=++appleGeneration;
    // The backend consumes the one-use authorization even if the test fails.
    appleDeadline=0;
    try{
      const result=await invoke<AppleProof>('wifi_apple_probe_selected');
      if(disposed||generation!==appleGeneration)return;
      appleProof=result;
      appleNote=result.paired_tls&&result.encrypted_afc&&result.dcim_directory
        ?'Защищённый доступ подтверждён. Галерея и загрузка по этому пути пока не включены.'
        :'Защищённый доступ полностью не подтверждён. Галерея недоступна.';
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
    }catch(e){error=String(e)}finally{refreshBusy=false}
  }
  onMount(()=>{
    // Read-only IPC status. No adapter lookup or listener on navigation/mount.
    void refresh();timer=setInterval(()=>{appleNow=Date.now();void refresh()},1000);
    void listen('import:localsend',()=>{dispatch('refresh');void refresh()}).then(fn=>{if(disposed)fn();else unlisten=fn;});
    void listen<string>('wifi-apple:stage',({payload})=>{
      if(disposed||appleBusy!=='probe')return;
      const stages:Record<string,string>={
        waiting_usb:'Ждём, пока Apple Devices зафиксирует отключение USB (до 30 секунд)…',
        waiting_network:'Ждём, пока выбранный iPhone появится в Apple Devices по Wi-Fi (до 30 секунд)…',
        verifying:'iPhone обнаружен. Проверяем доверенное зашифрованное соединение…',
        checking_afc:'Соединение подтверждено. Проверяем доступность DCIM без чтения фото…'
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
    }catch(e){error=String(e)}finally{busy=false;checkingNetwork=false;networkNote=''}
  }
  async function call(command:string,args?:Record<string,unknown>){
    if(busy)return;busy=true;error='';
    try{await invoke(command,args);await refresh()}catch(e){error=String(e)}finally{busy=false}
  }
</script>
<section class="wifi-panel" aria-label="Приём по Wi-Fi">
  <div class="wifi-head"><div><h2><svg viewBox="0 0 24 24" width="22" height="22" fill="none" stroke="currentColor" stroke-width="1.7" aria-hidden="true"><rect x="6" y="2" width="12" height="20" rx="3"/><path d="M10 4h4M10 19h4"/></svg> Приём по Wi-Fi</h2><p>Приём через LocalSend с iPhone в архив iPixly</p></div><span class:active={status?.active} class="badge">{draining?'Передача продолжается':status?.active?'● Приём включён':status?.starting?'Подключение…':'● Не подключено'}</span></div>
  {#if status?.active}
    <div class="hero">
      {#if draining}
        <strong>Передача продолжается</strong><p>Окно подключения закончилось. Уже разрешённые по PIN файлы продолжают поступать в архив; не отключайте телефон и ПК.</p>
      {:else}
      <strong>Готово к приёму</strong><p>На iPhone в LocalSend выберите фото и видео, нажмите «Отправить», выберите <b>iPixly</b> и введите PIN. Файлы сохраняются автоматически после правильного PIN. Повторное подтверждение на ПК не требуется. Начатая передача может завершиться после десяти минут.</p>
      <div class="pin-box"><div><small>PIN этого сеанса</small><strong>{status.pin??'—'}</strong></div><small>Подключение: {Math.ceil(status.expires_seconds/60)} мин.</small></div>
      {#if status.discovery==='announced'}<p class="hint">iPixly объявляется в домашней сети.</p>{:else if status.discovery==='starting'}<p class="hint">Запускаем автообнаружение…</p>{:else if status.discovery==='unavailable'}<p class="hint">Автообнаружение недоступно. Используйте адрес ниже.</p>{:else}<p class="hint">Автообнаружение выключено. Используйте ручной адрес.</p>{/if}
      {/if}
      <button class="stop" disabled={busy} on:click={()=>call('localsend_stop')}>Отключиться</button>
    </div>
    {#if !draining&&status.address}<div class="advanced"><strong>Если iPixly не появился в LocalSend</strong><p>На iPhone: «Отправить» → значок ручной отправки (рядом с поиском устройств) → IP. Введите только <code>{status.address.split(":")[0]}</code>, без порта. Полный адрес: <code>{status.address}</code>. В настройках LocalSend нужны шифрование (HTTPS) и порт 53317.</p><p class="hint">Если и адрес не работает, проверьте разрешение «Локальная сеть» для LocalSend, подключение к одной домашней сети и Allow LAN в VPN.</p></div>{/if}
  {:else}
    <div class="hero">
      <ol class="instructions">
        <li><strong>На iPhone установите бесплатный LocalSend.</strong> iPhone подключён к Wi-Fi; компьютер может быть в этой же домашней сети по кабелю Ethernet или Wi-Fi.</li>
        <li><strong>Нажмите «Подключиться».</strong> Эта кнопка включает приём на 10 минут. Отправьте выбранные фото и видео из LocalSend в iPixly и введите PIN на iPhone.</li>
      </ol>
      <p class="hint">За одну отправку: до 500 файлов, 16 ГиБ на файл и 64 ГиБ всего.</p>
      {#if needsChoice}
        <label>Найдено несколько сетей. Выберите домашнюю:
          <select bind:value={selectedIp} disabled={busy||status?.starting}>
            <option value="" disabled>Выберите сеть</option>
            {#each interfaces as v}<option value={v.ip}>{v.label} · {v.kind} · {v.ip}</option>{/each}
          </select>
        </label>
      {/if}
      {#if !archive}<p class="hint">Сначала выберите папку архива.</p>{/if}
      <button class="primary" disabled={!archive||busy||status?.starting||(needsChoice&&!selectedIp)} on:click={connect}>{busy||status?.starting?'Подключение…':'Подключиться'}</button>
      {#if checkingNetwork}<p class="hint" role="status">{networkNote}</p>{:else if busy||status?.starting}<p class="hint">Открываем приём в выбранной частной сети. Повторно нажимать не нужно.</p>{/if}
      <p class="hint">Если Windows спросит доступ для установленного iPixly, разрешите только <b>частные сети</b>. Брандмауэр отключать не нужно.</p>
    </div>

  {/if}
  {#if status && (status.accepted_files??0)>0}
    <div class="receive-progress" role="status">
      <strong>{status.transferring?'Сохранение файлов':(status.received_files??0)===(status.accepted_files??0)?'Отправление сохранено':'Отправление завершено не полностью'}</strong>
      <progress aria-label="Сохранённые файлы" max={status.accepted_files??1} value={status.received_files??0}></progress>
      <p>{status.received_files??0} из {status.accepted_files} файлов · {((status.received_bytes??0)/1048576).toLocaleString('ru-RU',{maximumFractionDigits:1})} МиБ проверено{#if status.failed_files} · ошибок: {status.failed_files}{/if}</p>
    </div>
  {/if}
  <details class="apple-diagnostic">
    <summary>Дополнительно: диагностика Apple Devices</summary>
    <p class="hint">Экспериментальная диагностика Apple Devices: без чтения медиатеки, передачи и удаления файлов. Работает только по вашему запросу.</p>
    <ol class="apple-steps">
      <li>Подключите кабель. В Apple Devices включите «Показывать этот iPhone по Wi‑Fi» и нажмите «Применить». ПК и iPhone должны быть в одной частной локальной сети.</li>
      <li>В iPixly закончите сканирование нужного iPhone по USB. Импорт должен быть остановлен или на паузе.</li>
      <li>Найдите iPhone, подготовьте проверку, отсоедините кабель и проверьте подключение. Если iPhone исчезает из самого Apple Devices без кабеля, сначала восстановите обнаружение в Apple Devices: iPixly не сможет открыть этот канал. Для передачи файлов используйте LocalSend выше.</li>
    </ol>
    <div class="apple-actions">
      <button type="button" disabled={!!appleBusy||appleArmed} on:click={discoverApple}>{appleBusy==='discover'?'Поиск…':'Найти iPhone'}</button>
      <button type="button" disabled={!!appleBusy||appleArmed||!archive||!appleDiscovery} on:click={armApple}>{appleBusy==='arm'?'Подготовка…':'Подготовить'}</button>
      <button type="button" disabled={!!appleBusy||!appleArmed} on:click={probeApple}>{appleBusy==='probe'?'Проверяем…':'Проверить'}</button>
      {#if appleArmed||appleBusy==='probe'||appleBusy==='arm'||appleBusy==='cancel'}<button type="button" disabled={appleBusy==='cancel'} on:click={cancelApple}>Отмена</button>{/if}
    </div>
    {#if appleDiscovery}
      <p class="apple-counts" role="status">USB: {appleDiscovery.usb_count} · Сеть: {appleDiscovery.network_count} · Оба: {appleDiscovery.both_count} · Неоднозначные: {appleDiscovery.ambiguous_count}</p>
    {/if}
    {#if appleArmed}<p class="hint">Разрешение: ещё {Math.floor(appleRemaining/60)}:{String(appleRemaining%60).padStart(2,'0')}</p>{:else if appleDeadline>0}<p class="hint">Время подготовки истекло. Подключите кабель и подготовьте проверку заново.</p>{/if}
    {#if appleProof}<div class="apple-proof" aria-label="Результат проверки"><span>Парное TLS: {appleProof.paired_tls?'да':'нет'}</span><span>Шифрованный AFC: {appleProof.encrypted_afc?'да':'нет'}</span><span>Каталог DCIM: {appleProof.dcim_directory?'доступен':'не подтверждён'}</span></div>{/if}
    {#if appleNote}<p class="apple-result" role="status">{appleNote}</p>{/if}
    {#if appleError}<p class="error" role="alert">{appleError}</p>{/if}
    <p class="hint">VPN может блокировать локальный доступ: при необходимости разрешите LAN в своём VPN. Брандмауэр не отключайте.</p>
  </details>
  <details class="connection-help">
    <summary>Не видно устройство?</summary>
    <ol>
      <li>На iPhone проверьте разрешение «Локальная сеть» для LocalSend в настройках iOS.</li>
      <li>ПК и телефон должны быть в одной домашней сети. Подключение ПК по Ethernet и телефона по Wi-Fi подходит.</li>
      <li>VPN может блокировать локальный трафик. В настройках вашего VPN разрешите доступ к локальной сети (Allow LAN), если такая опция есть.</li>
      <li>В Windows разрешайте доступ iPixly только в частном сетевом профиле. Не отключайте брандмауэр.</li>
    </ol>
  </details>
  {#if !checkingNetwork&&!busy&&!status?.starting&&(error||status?.error)}<p class="error" role="alert">{error||status?.error}</p>{/if}
</section>
<style>
 .wifi-panel{padding:14px;max-width:640px;margin:8px auto;border:1px solid var(--border);border-radius:10px;color:inherit}
 .wifi-head{display:flex;justify-content:space-between;align-items:flex-start;gap:14px;flex-wrap:wrap}.wifi-head h2{font-size:20px;margin:0 0 4px;display:flex;align-items:center;gap:6px}.wifi-head p{margin:0;opacity:.75}
 .wifi-panel p{margin:10px 0;overflow-wrap:anywhere;line-height:1.45}.wifi-panel label{display:block;margin:12px 0}
 .badge{font-size:12px;border-radius:16px;padding:6px 10px;color:var(--text-secondary);background:var(--bg-grid)}.badge.active{color:var(--success);background:var(--success-bg)}
 .hero,.receive-progress{margin:10px 0;padding:12px;border-radius:8px;background:var(--bg-secondary)}.receive-progress{border:1px solid var(--selection-border)}.receive-progress progress{display:block;width:100%;height:5px;margin-top:8px;accent-color:var(--accent-fill)}
 .instructions{display:grid;gap:8px;padding-left:18px;line-height:1.35;margin:0 0 10px}
 .wifi-panel select,.wifi-panel input:not([type=checkbox]){display:block;width:100%;max-width:450px;margin-top:6px;padding:10px;border:1px solid var(--border-strong);border-radius:8px;background:inherit;color:inherit;box-sizing:border-box}
 .wifi-panel select option{color:var(--text-primary);background:var(--bg-secondary)}.wifi-panel button{border:1px solid var(--border-strong);border-radius:9px;padding:10px 16px;background:transparent;color:inherit;cursor:pointer;margin:4px 6px 4px 0}
 .wifi-panel button.primary{background:var(--accent-fill);border-color:var(--accent-fill);color:#fff;font-weight:600}.hero button.primary{font-size:13px;min-width:130px;padding:8px 14px}.wifi-panel button:disabled{opacity:.45;cursor:default}
 .wifi-panel button.stop{color:var(--danger)}.wifi-panel ul{max-height:180px;overflow:auto;padding-left:18px}.hint{opacity:.8;font-size:.91em}.error{color:var(--danger)}.checkbox{font-size:.95em}
 .pin-box{display:flex;gap:20px;align-items:center;justify-content:space-between;flex-wrap:wrap;border-radius:10px;padding:14px;background:var(--success-bg)}.pin-box strong{display:block;font-size:26px;letter-spacing:3px;margin-top:4px}.pin-box small{opacity:.8}
 .wifi-panel button.advanced-toggle{border:none;padding:6px 0;color:inherit;opacity:.8}.advanced{background:var(--bg-secondary);padding:10px 14px;border-radius:9px;margin-top:8px}
 .connection-help{margin:8px 0;font-size:12px;color:var(--text-secondary)}.connection-help summary{cursor:pointer;color:var(--text-primary)}.connection-help ol{padding-left:18px;line-height:1.5;margin:6px 0}.connection-help li{margin:4px 0}
 .apple-diagnostic{border-top:1px solid var(--border);padding-top:9px;margin:10px 0;font-size:12px;color:var(--text-secondary)}.apple-diagnostic summary{cursor:pointer;color:var(--text-primary);font-weight:600;padding:2px 0}
 .apple-steps{margin:6px 0;padding-left:18px;line-height:1.45}.apple-steps li{margin:4px 0}.apple-actions{display:flex;flex-wrap:wrap;gap:4px}.apple-diagnostic .apple-actions button{font-size:12px;padding:5px 8px;margin:2px 0;border-radius:6px}.apple-counts,.apple-proof{font-size:11px;color:var(--text-secondary);line-height:1.45}.apple-proof{display:flex;flex-wrap:wrap;gap:5px 10px}.apple-result{color:var(--text-primary)}
</style>
