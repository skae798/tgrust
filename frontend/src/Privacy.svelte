<script lang="ts">
  import type {Privacy,PrivacyView} from './lib/privacy';
  import {privacyKeys,privacyInfo,audienceLabel,canSavePrivacy} from './lib/privacy';
  import type {PrivacyKey} from './lib/generated/PrivacyKey';
  import type {PrivacyAudience} from './lib/generated/PrivacyAudience';
  export let manager:Privacy;export let state:PrivacyView;
  let dialog:HTMLDialogElement;
  function mount(node:HTMLDialogElement){const opener=document.activeElement as HTMLElement|null;node.showModal();node.querySelector<HTMLButtonElement>('.privacy-refresh')?.focus();return{destroy(){node.close();if(state.restoreFocus && opener?.isConnected)opener.focus();}};}
  function focusRefresh(){dialog.querySelector<HTMLButtonElement>('.privacy-refresh')?.focus();}
  function save(key:PrivacyKey){focusRefresh();void manager.save(key);}
  function retry(key:PrivacyKey){focusRefresh();void manager.retry(key);}
</script>
<dialog bind:this={dialog} use:mount class="modal privacy-modal" aria-labelledby="privacy-title" on:cancel|preventDefault={()=>manager.close()}>
  <header><h2 id="privacy-title">Конфиденциальность</h2><button class="privacy-refresh" aria-label="Обновить настройки конфиденциальности" on:click={()=>void manager.refresh()}>↻</button><button class="privacy-close" aria-label="Закрыть" on:click={()=>manager.close()}>×</button></header>
  <div class="privacy-content">
    {#each privacyKeys as key (key)}
      {@const row=state.rows[key]}
      <section data-privacy-key={key} aria-busy={!!row.busy} aria-labelledby={`privacy-heading-${key}`}>
        <h3 id={`privacy-heading-${key}`}>{privacyInfo[key].title}</h3>
        <label for={`privacy-choice-${key}`}>{privacyInfo[key].question}</label>
        <select class="privacy-choice" id={`privacy-choice-${key}`} value={row.selected??''} disabled={!!row.busy || !row.current?.editable} on:change={(event)=>manager.select(key,event.currentTarget.value as PrivacyAudience)}>
          {#if row.current?.audience===null}<option value="">Особые правила</option>{:else if !row.current}<option value="">{row.busy?'Загрузка…':'Недоступно'}</option>{/if}
          {#if row.current && row.current.audience!==null}{#each privacyInfo[key].choices as audience}<option value={audience}>{audienceLabel[audience]}</option>{/each}{/if}
        </select>
        {#if row.current && !row.current.editable}<p class="privacy-detail">Измените эти правила в другом клиенте Telegram.</p>{:else if row.current?.exception_rules}<p class="privacy-detail">Правил для исключений — {row.current.exception_rules}</p>{/if}
        {#if row.busy}<p class="privacy-progress" role="status">{row.busy==='load'?'Загрузка…':'Сохранение…'}</p>{/if}
        {#if row.error}<p class="privacy-error" role="alert">{row.error}</p><button class="privacy-retry" disabled={!!row.busy} on:click={()=>retry(key)}>Повторить загрузку</button>{/if}
        {#if row.status}<p class="privacy-status" role="status">{row.status}</p>{/if}
        <button class="privacy-save primary" aria-label={`Сохранить «${privacyInfo[key].title}»`} disabled={!canSavePrivacy(key,row)} on:click={()=>save(key)}>Сохранить</button>
      </section>
    {/each}
  </div>
</dialog>
<style>
.privacy-modal{width:min(500px,calc(100vw - 24px));max-height:calc(100dvh - 40px);padding:18px;display:flex;flex-direction:column;gap:12px}.privacy-modal header{display:flex;align-items:center;gap:8px;flex-shrink:0}.privacy-modal h2{flex:1;min-width:0;overflow-wrap:anywhere}.privacy-content{min-height:80px;overflow:auto;padding:4px;display:flex;flex-direction:column;gap:20px}.privacy-content section{display:flex;flex-direction:column;gap:8px;border-bottom:1px solid var(--line);padding-bottom:16px}.privacy-content h3{margin:0}.privacy-content p{margin:0;white-space:pre-wrap;overflow-wrap:anywhere}.privacy-content label{font-size:14px}.privacy-content select{width:100%;min-width:0}.privacy-detail,.privacy-progress{font-size:13px;color:var(--muted)}.privacy-save,.privacy-retry{align-self:flex-end;max-width:100%;white-space:normal}.privacy-error{color:#b3261e}@media(prefers-color-scheme:dark){.privacy-error{color:#ffb4ab}}
</style>
