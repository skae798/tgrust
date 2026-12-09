<script lang="ts">
  import {onMount,tick} from 'svelte';
  import {MessageSearch,type SearchView,searchKey} from './lib/search';
  import type {SearchHit} from './lib/generated/SearchHit';
  export let manager:MessageSearch;
  export let state:SearchView;
  export let currentChat:string|null=null;
  export let chatTitle='Текущий чат';
  let viewport:HTMLDivElement;
  let top=0,height=400,focused=-1,previous='';
  const row=100;
  $: identity=`${state.account}/${state.connection}/${state.scope}/${state.request}/${state.query}/${state.dialog}`;
  $: if(identity!==previous){previous=identity;top=0;focused=-1;if(viewport)viewport.scrollTop=0;}
  $: start=Math.max(0,Math.floor(top/row)-4);
  $: end=Math.min(state.hits.length,Math.ceil((top+height)/row)+4);
  $: visible=state.hits.slice(start,end);
  function mount(node:HTMLDialogElement){
    const previous=document.activeElement as HTMLElement|null;
    node.showModal();node.querySelector<HTMLInputElement>('input')?.focus();
    return {destroy(){node.close();if(!state.navigated && previous?.isConnected)previous.focus();}};
  }
  function scroll(){
    top=viewport.scrollTop;
    if(top+viewport.clientHeight>=viewport.scrollHeight-160 && state.page>=0 && !state.error)void manager.more();
  }
  async function navigate(event:KeyboardEvent){
    if(!['ArrowDown','ArrowUp','Home','End'].includes(event.key))return;
    event.preventDefault();event.stopPropagation();
    const index=Number((document.activeElement?.closest('[data-result-index]') as HTMLElement|undefined)?.dataset.resultIndex ?? -1);
    const direction=event.key==='ArrowUp' || event.key==='End'?-1:1;
    let next=event.key==='Home'?0:event.key==='End'?state.hits.length-1:index<0?(direction<0?state.hits.length-1:0):index+direction;
    if(next<0 || next>=state.hits.length)return;
    focused=next;viewport.scrollTop=Math.max(0,next*row-viewport.clientHeight/2);top=viewport.scrollTop;
    await tick();viewport.querySelector<HTMLButtonElement>(`[data-result-index="${next}"] button`)?.focus();
  }
  function choose(hit:SearchHit){const previous=document.activeElement;void manager.choose(hit,()=>document.activeElement===previous || document.activeElement===document.body);}
  function scope(dialog:string){manager.change(state.query,dialog || null);if(state.query.trim())void manager.submit();}
  onMount(()=>{const observer=new ResizeObserver(()=>{height=viewport.clientHeight;});observer.observe(viewport);height=viewport.clientHeight;return()=>observer.disconnect();});
</script>

<dialog use:mount class="modal message-search-modal" aria-labelledby="message-search-title" on:cancel|preventDefault={()=>manager.close()}>
  <header><h2 id="message-search-title">Поиск по сообщениям</h2><button class="close-search" aria-label="Закрыть поиск" on:click={()=>manager.close()}>×</button></header>
  <form on:submit|preventDefault={()=>void manager.submit()}>
    {#if currentChat}<label for="message-search-scope">Область поиска</label><select id="message-search-scope" value={state.dialog ?? ''} on:change={(event)=>scope(event.currentTarget.value)}><option value="">Все чаты</option><option value={currentChat}>{chatTitle}</option></select>{/if}
    <label for="message-search-query">Текст сообщения</label><div class="message-search-form"><input id="message-search-query" type="search" value={state.query} maxlength="4096" on:input={(event)=>manager.change(event.currentTarget.value)} /><button type="submit" class="primary" disabled={!state.query.trim()}>Найти</button></div>
  </form>
  <p class="search-status" role="status">{state.busy ? 'Поиск…' : state.opening ? 'Открытие сообщения…' : state.page>=0 ? state.hits.length ? `Показано сообщений: ${state.hits.length}` : 'Сообщения не найдены' : 'Введите запрос и нажмите «Найти»'}</p>
  {#if state.error}<p class="search-error" role="alert">{state.error}</p>{/if}
  <div class="message-search-results" role="listbox" aria-label="Результаты поиска" tabindex={focused<0?0:-1} bind:this={viewport} on:scroll={scroll} on:keydown={navigate}>
    <ol role="presentation" style:height={`${state.hits.length*row}px`}>
      {#each visible as hit,index (searchKey(hit))}
        {@const position=start+index}
        <li role="presentation" data-result-index={position} style:top={`${position*row}px`}>
          <button role="option" aria-selected={focused===position} aria-posinset={position+1} aria-setsize={state.hits.length} class="message-search-result" data-search-chat={hit.chat.id} data-search-message={hit.message} tabindex={focused===position?0:-1} on:focus={()=>focused=position} on:click={()=>choose(hit)}><strong dir="auto">{hit.chat.title}{#if hit.target.topic!==null}<small> · Тема {hit.target.topic}</small>{/if}</strong><span dir="auto">{hit.sender}</span><p dir="auto">{hit.summary}</p></button>
        </li>
      {/each}
    </ol>
  </div>
  <footer>{#if state.hasMore}<button class="search-more" disabled={state.busy || !!state.opening} on:click={()=>void manager.more()}>{state.error?'Повторить':state.page<0?'Повторить поиск':'Показать ещё'}</button>{/if}<small>↑ / ↓ · Home / End — выбрать результат · Enter — открыть</small></footer>
</dialog>
