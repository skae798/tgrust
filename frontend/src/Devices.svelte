<script lang="ts">
  import {tick} from 'svelte';
  import type {Devices,DevicesView} from './lib/devices';
  import type {DeviceSession} from './lib/generated/DeviceSession';
  import {deviceName,deviceTimestamp,deviceTtlDays,deviceTtlLabel,joined,canSaveDeviceTtl} from './lib/devices';
  export let manager:Devices;export let state:DevicesView;
  let dialog:HTMLDialogElement;let opener:HTMLElement|null=null;let seen=-1;
  $: busy=!!state.busy || !!state.confirmation;
  $: if(dialog && seen!==state.focusVersion){seen=state.focusVersion;void focus(state.focus);}
  async function focus(target:DevicesView['focus']){await tick();if(!dialog.isConnected || manager.value!==state)return;const node=target==='opener' && opener?.isConnected?opener:dialog.querySelector<HTMLElement>(target==='confirmation'?'.devices-confirm-cancel':target==='retry'?'.devices-retry':target==='scroll'?'.devices-scroll':'.devices-refresh');node?.focus();}
  function mount(node:HTMLDialogElement){const original=document.activeElement as HTMLElement|null;node.showModal();return{destroy(){node.close();if(state.restoreFocus && original?.isConnected)original.focus();}};}
  function terminate(event:MouseEvent,id:string){opener=event.currentTarget as HTMLElement;manager.askTerminate(id);}
  function terminateOthers(event:MouseEvent){opener=event.currentTarget as HTMLElement;manager.askTerminateOthers();}
  function escape(){if(state.confirmation)manager.cancelConfirmation();else manager.close();}
  const fields=(session:DeviceSession)=>[
    ['Приложение',joined([session.application,session.app_version])],['Система',joined([session.platform,session.system_version])],
    ['IP-адрес',session.ip],['Местоположение',joined([session.country,session.region])],
    ['Вход выполнен',deviceTimestamp(session.created)],['Последняя активность',deviceTimestamp(session.active)],
  ];
</script>
<dialog bind:this={dialog} use:mount class="modal devices-modal" aria-labelledby={state.confirmation?'device-confirm-title':'devices-title'} aria-describedby={state.confirmation?'device-confirm-body':undefined} on:cancel|preventDefault={escape}>
  <header><h2 id="devices-title">Устройства</h2><button class="devices-refresh" aria-label="Обновить устройства" disabled={busy} on:click={()=>void manager.refresh()}>↻</button><button class="devices-close" aria-label="Закрыть" on:click={()=>manager.close()}>×</button></header>
  <!-- A named scroll region needs keyboard focus for PageUp/PageDown. -->
  <!-- svelte-ignore a11y_no_noninteractive_tabindex -->
  <div class="devices-scroll" tabindex="0" role="region" aria-label="Сеансы устройств" aria-busy={!!state.busy}>
    <div class="devices-body" hidden={!!state.confirmation}>
      {#if state.status}<p class="devices-status" role="status">{state.status}</p>{/if}
      {#if state.error}<p class="devices-error" role="alert">{state.error}</p><button class="devices-retry" disabled={busy} on:click={()=>void manager.refresh()}>Обновить список</button>{/if}
      {#if state.snapshot}
        {#each [true,false] as current}
          {@const sessions=state.snapshot.sessions.filter(session=>session.current===current)}
          {#if sessions.length}
            <section class="device-group" data-devices-group={current?'current':'others'} aria-label={current?'Это устройство':'Другие сеансы'}>
              <h3>{current?'Это устройство':'Другие сеансы'}</h3>
              {#each sessions as session (session.id)}
                <article class="device-row" data-device-id={session.id}>
                  <details><summary><strong class="device-name">{deviceName(session)}</strong><span>{joined([session.application,session.app_version,session.platform,session.system_version])}</span></summary>
                    <dl>{#each fields(session) as [title,value] (title)}{#if value.trim()}<dt>{title}</dt><dd>{value}</dd>{/if}{/each}</dl>
                    {#if session.official}<p class="device-flag">Официальное приложение Telegram</p>{/if}
                    {#if session.password_pending}<p class="device-flag">Ожидает облачного пароля</p>{/if}
                    {#if session.unconfirmed}<p class="device-flag">Неподтверждённый сеанс</p>{/if}
                  </details>
                  {#if session.can_terminate}<button class="device-terminate destructive" disabled={busy} aria-label={`Завершить сеанс: ${deviceName(session)}`} on:click={(event)=>terminate(event,session.id)}>Завершить</button>{/if}
                </article>
              {/each}
            </section>
            {#if !current}<button class="devices-terminate-others destructive" disabled={busy} on:click={terminateOthers}>Завершить все остальные сеансы</button>{/if}
          {:else if !current}<p class="devices-empty">Других активных сеансов нет</p>{/if}
        {/each}
        <section class="device-ttl"><h3>Автозавершение текущего сеанса</h3><label for="device-ttl">Период неактивности</label><select id="device-ttl" class="devices-ttl" value={state.selectedTtl} disabled={busy} on:change={(event)=>manager.selectTtl(Number(event.currentTarget.value))}>
          {#if !deviceTtlDays.includes(state.snapshot.inactive_ttl_days)}<option value={state.snapshot.inactive_ttl_days}>{deviceTtlLabel(state.snapshot.inactive_ttl_days)}</option>{/if}
          {#each deviceTtlDays as days}<option value={days}>{deviceTtlLabel(days)}</option>{/each}
        </select><button class="devices-ttl-save primary" disabled={!canSaveDeviceTtl(state)} on:click={()=>void manager.saveTtl()}>Сохранить срок</button></section>
      {/if}
    </div>
    {#if state.confirmation}<section class="devices-confirmation" aria-labelledby="device-confirm-title"><h3 id="device-confirm-title">{state.confirmation.title}</h3><p id="device-confirm-body" class="device-confirm-body">{state.confirmation.body}</p><div class="dialog-actions"><button class="devices-confirm-cancel" on:click={()=>manager.cancelConfirmation()}>Отмена</button><button class="devices-confirm-accept destructive" on:click={()=>void manager.confirm()}>{state.confirmation.action}</button></div></section>{/if}
  </div>
</dialog>
<style>
.devices-modal{width:min(500px,calc(100vw - 24px));max-height:calc(100dvh - 40px);padding:18px;display:flex;flex-direction:column;gap:12px}.devices-modal header{display:flex;align-items:center;gap:8px;flex-shrink:0}.devices-modal h2{flex:1}.devices-scroll{min-height:80px;overflow:auto;padding:5px}.devices-body{display:flex;flex-direction:column;gap:16px}.devices-body[hidden]{display:none}.devices-modal h3{font-size:15px;margin:0 0 10px}.devices-modal p{white-space:pre-wrap;overflow-wrap:anywhere}.device-row{border:1px solid var(--line);border-radius:10px;margin:8px 0;padding:12px;display:flex;flex-direction:column;gap:10px}.device-row details{min-width:0}.device-row summary{cursor:pointer;overflow-wrap:anywhere;border-radius:4px}.device-name{display:inline}.device-row summary span{display:block;color:var(--muted);font-size:13px;margin-top:6px}.device-row dl{font-size:13px;margin:12px 0}.device-row dt{font-weight:600;margin-top:8px}.device-row dd{margin:3px 0;overflow-wrap:anywhere;white-space:pre-wrap}.device-flag{font-size:13px;color:var(--muted)}.device-terminate,.devices-retry,.devices-ttl-save{align-self:flex-end}.device-ttl{display:flex;flex-direction:column;gap:10px}.device-ttl select{width:100%;min-width:0}.devices-confirmation{display:flex;flex-direction:column;gap:16px}.devices-confirmation .dialog-actions{flex-wrap:wrap}.devices-modal button{white-space:normal;overflow-wrap:anywhere}.devices-modal .destructive,.devices-error{color:#b3261e}.device-row summary:focus-visible{outline:3px solid var(--accent);outline-offset:2px}@media(prefers-color-scheme:dark){.devices-modal .destructive,.devices-error{color:#ffb4ab}}
</style>
