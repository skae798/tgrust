import assert from 'node:assert/strict';
import {spawnSync} from 'node:child_process';

/** Real embedded IPC, private native keyboard input and fictional search results. */
export async function checkSearch({script,click,until,keys,chord,screenshot,command,session,settledHistory}) {
  async function root(){for(let i=0;i<3 && await script('return !!document.querySelector(".back-button");');i++)await click('.back-button');}
  async function seed(replaced=false){
    await script('window.__searchReady=false;window.__TAURI_INTERNALS__.invoke("execute",{request:{kind:"demo_search",account:"demo",replaced:arguments[0]},connection:document.querySelector(".sidebar-footer").dataset.connection}).then(()=>window.__searchReady=true);',[replaced]);
    await until(()=>script('return window.__searchReady;'),'Search fixtures unavailable');
  }
  async function search(query,count){
    await script('const n=document.querySelector("#message-search-query");n.value=arguments[0];n.dispatchEvent(new Event("input",{bubbles:true}));n.closest("form").requestSubmit();',[query]);
    await until(()=>script('const n=document.querySelector(".message-search-modal .search-status");return n && (arguments[0]===0?n.textContent.includes("Сообщения не найдены"):n.textContent===`Показано сообщений: ${arguments[0]}`);',[count]),`Search did not return ${count} hits`);
  }
  async function open(global=false){await chord(global?['\uE009','\uE008']:['\uE009'],'f');await until(()=>script('return document.activeElement?.id==="message-search-query";'),'Search did not receive keyboard focus');}
  async function original(id){
    await until(()=>script('const v=document.querySelector(".history"),n=document.querySelector(`[data-message-anchor="${arguments[0]}"]`);if(!v || !n || document.querySelector(".message-search-modal"))return false;const a=v.getBoundingClientRect(),b=n.getBoundingClientRect();return v.dataset.jumpMessage===String(arguments[0]) && v.dataset.positioning==="false" && document.activeElement===n && b.bottom>a.top && b.top<a.bottom;',[id]),`Search target ${id} did not receive visible scoped focus`);
    await settledHistory();
  }
  await command('POST',`/session/${session}/window/rect`,{width:1120,height:760});
  await script('const n=document.querySelector(".account-bar select");n.value="demo";n.dispatchEvent(new Event("change",{bubbles:true}));');
  await until(()=>script('return !document.querySelector(".account-bar select").disabled && document.querySelector(".sidebar-footer").textContent.includes("Подключено");'),'Search account did not connect');
  await root();await seed();await click('.refresh-dialogs');
  await until(()=>script('return !document.querySelector(".refresh-dialogs").disabled;'),'Search dialogs did not refresh');
  await click('.chat-list-row[data-dialog-id="1"] .chat-button');
  await until(()=>script('return !!document.querySelector(".history") && !document.querySelector(".progress-line");'),'Search source did not load');
  if(await script('return !!document.querySelector(".history-newer");'))await script('document.querySelector(".history-newer button:last-child").click();');
  await until(()=>script('return document.querySelector(".history")?.dataset.historyThrough==="6160" && document.querySelector(".history").dataset.positioning==="false";'),'Search source did not reach its latest window');
  await script('const n=document.querySelector("#message");n.value="Synthetic search source draft";n.dispatchEvent(new Event("input",{bubbles:true}));');
  await command('POST',`/session/${session}/window/rect`,{width:390,height:760});await settledHistory();
  if(process.env.GDK_BACKEND==='x11'){
    const found=spawnSync('xdotool',['search','--onlyvisible','--name','^tgrust Preview$'],{encoding:'utf8'});assert.equal(found.status,0,found.stderr);
    const focused=spawnSync('xdotool',['windowfocus','--sync',found.stdout.trim().split('\n')[0]],{encoding:'utf8'});assert.equal(focused.status,0,focused.stderr);
  }
  await until(()=>script('return document.hasFocus();'),'Search lacks native foreground focus');
  await open();assert.equal(await script('return document.querySelector("#message-search-scope").value;'),'1','Ctrl+F did not scope to the entire current chat');
  await search('Synthetic needle',50);
  assert(await script('return document.querySelectorAll(".message-search-result").length<20 && !document.querySelector(".message-search-results script,.message-search-results b") && !window.__searchUnsafe && [...document.querySelectorAll(".message-search-result")].some(n=>n.textContent.includes("<script>"));'),'Search parsed markup or failed to virtualize results');
  await script('document.querySelector(".message-search-results").focus();');await keys('\uE010');
  await until(()=>script('return document.querySelector(".message-search-modal .search-status").textContent==="Показано сообщений: 100";'),'Near-bottom search paging did not append');
  assert.equal(await script('return document.activeElement?.dataset.searchMessage;'),'6110','Appending a page moved the focused search hit');
  await click('.search-more');await until(()=>script('return document.querySelector(".message-search-modal .search-status").textContent==="Показано сообщений: 150";'),'Third search page unavailable');
  await click('.search-more');await until(()=>script('return document.querySelector(".message-search-modal .search-status").textContent==="Показано сообщений: 159" && !document.querySelector(".search-more");'),'Last search page did not terminate');
  assert(await script('const n=document.querySelector(".message-search-modal").getBoundingClientRect();return document.querySelectorAll(".message-search-result").length<20 && document.documentElement.scrollWidth<=innerWidth && n.left>=0 && n.right<=innerWidth;'),'Paged search overflowed a narrow window');
  const labels=await script('return [...document.querySelectorAll(".message-search-result strong,.message-search-result>span")].map(n=>{const r=document.createRange();r.selectNodeContents(n);return {box:n.getBoundingClientRect().height,text:r.getBoundingClientRect().height};});');
  assert(labels.every(n=>n.box+0.5>=n.text),`Search title/sender lines are clipped: ${JSON.stringify(labels)}`);
  await keys('\uE010');await until(()=>script('return document.activeElement?.dataset.searchMessage==="6001";'),'End did not reach the final virtual search hit');
  await screenshot('tauri-search-paged-narrow.png');await keys('\uE007');await original(6001);
  assert.equal(await script('return document.querySelector("#message").value;'),'Synthetic search source draft');await screenshot('tauri-search-target-narrow.png');
  await open();await search('No synthetic matches',0);await keys('\uE00C');
  assert(await script('return !document.querySelector(".message-search-modal") && document.activeElement?.dataset.messageAnchor==="6001" && !!document.querySelector(".history");'),'Escape changed the conversation or failed to restore the opener');
  await open(true);assert.equal(await script('return document.querySelector("#message-search-scope").value;'),'','Ctrl+Shift+F did not choose global search');
  await search('Synthetic external needle',1);await script('document.querySelector(".message-search-results").focus();');await keys('\uE015');await keys('\uE007');await original(15001);
  assert(await script('const n=document.querySelector(".conversation-header h2");return n.textContent==="<b>Synthetic external</b>" && !n.querySelector("b");'),'External search chat metadata was missing or parsed as markup');
  await script('const n=document.querySelector("#message");n.value="Synthetic external search draft";n.dispatchEvent(new Event("input",{bubbles:true}));');
  await command('POST',`/session/${session}/window/rect`,{width:1120,height:760});await settledHistory();await click('.refresh-dialogs');
  await until(()=>script('return !document.querySelector(".refresh-dialogs").disabled && document.querySelector(".conversation-header h2")?.textContent==="<b>Synthetic external</b>";'),'Refreshing lost the externally selected chat');
  const previous=await script('return document.querySelector(".sidebar-footer").dataset.connection;');
  await script('window.__TAURI_INTERNALS__.invoke("execute",{request:{kind:"demo_disconnect",account:"demo"},connection:null});');
  await until(()=>script('return document.querySelector(".sidebar-footer").dataset.connection!==arguments[0] && document.querySelector(".sidebar-footer").textContent.includes("Подключено") && document.querySelector("#message")?.value==="Synthetic external search draft";',[previous]),'External search chat/draft did not survive recovery');
  await root();await click('.chat-list-row[data-dialog-id="14"] .chat-button');await until(()=>script('return !!document.querySelector(`.topic-button[data-topic="100"]`);'),'Search forum unavailable');await click('.topic-button[data-topic="100"]');
  await until(()=>script('return document.querySelector(".history")?.dataset.positioning==="false";'),'Search forum did not settle');await open();
  assert.equal(await script('return document.querySelector("#message-search-scope").value;'),'14');await search('Synthetic forum needle',3);
  await script('document.querySelector(`.message-search-result[data-search-message="14002"]`).focus();');await keys('\uE007');await original(14002);
  assert.equal(await script('return !!document.querySelector(`[data-message-anchor="14001"]`);'),false,'Forum search mixed topics');await screenshot('tauri-search-forum-target.png');
  await open();await search('Synthetic forum needle',3);await script('document.querySelector(`.message-search-result[data-search-message="14003"]`).focus();');await keys('\uE007');await original(14003);
  assert(await script('return document.querySelector(".conversation-header h2").textContent.includes("Общ");'),'Search did not route to General');
  await open(true);await search('Synthetic timed needle',1);
  assert(await script('const n=document.querySelector(".message-search-result");return !n.disabled && n.textContent.includes("Самоуничтожающееся") && !n.textContent.includes("Synthetic timed needle");'),'Timed search excerpt was exposed or its location disabled');
  await script('document.querySelector(".message-search-result").focus();');await keys('\uE007');await original(6150);
  assert(await script('const n=document.querySelector(`[data-message-anchor="6150"]`),p=n.querySelector(".message-text");return !n.querySelector(".open-playback,.open-photo,.reveal-media,video,audio") && (getComputedStyle(p).userSelect==="none" || getComputedStyle(p).webkitUserSelect==="none");'),'Locating a timed result enabled media preparation or text selection');
  await open(true);await search('Synthetic needle 6160',1);await seed(true);await script('document.querySelector(".message-search-result").focus();');await keys('\uE007');
  await until(()=>script('return document.querySelector(".message-search-modal .search-error")?.textContent.includes("недоступно");'),'A removed search target did not report its failure');
  assert.equal(await script('return document.querySelector(".history").dataset.jumpMessage;'),'6150','Failed search target replaced the source window');
  await script('const n=document.querySelector("#message-search-query"),f=n.closest("form");for(const text of ["Synthetic external needle","Other synthetic needle"]){n.value=text;n.dispatchEvent(new Event("input",{bubbles:true}));f.requestSubmit();}');
  await until(()=>script('return document.querySelector(".message-search-modal .search-status").textContent==="Показано сообщений: 5";'),'Replacement search did not finish');
  assert(await script('return [...document.querySelectorAll(".message-search-result")].every(n=>n.dataset.searchChat==="5" && n.textContent.includes("Other synthetic needle"));'),'Late search results leaked across queries');await keys('\uE00C');
  const retainedConnection=await script('return document.querySelector(".sidebar-footer").dataset.connection;');
  await root();await script('const n=document.querySelector(".account-bar select");n.value="demo-work";n.dispatchEvent(new Event("change",{bubbles:true}));');
  await until(()=>script('return !document.querySelector(".account-bar select").disabled && document.querySelector(".sidebar-footer").textContent.includes("Подключено");'),'Second search account did not connect');
  await click('.message-search-open');await search('needle',0);await keys('\uE00C');
  await command('POST',`/session/${session}/refresh`,{});
  await until(()=>script('return document.querySelector(".account-bar select")?.value==="demo" && document.querySelector(".sidebar-footer").textContent.includes("Подключено") && !document.querySelector(".message-search-open").disabled;'),'Reloaded Preview did not restore its native session');
  assert.equal(await script('return document.querySelector(".sidebar-footer").dataset.connection;'),retainedConnection,'Reload unexpectedly replaced the live native connection');
  await click('.message-search-open');await search('needle',50);await keys('\uE00C');
}
