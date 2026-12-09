import assert from 'node:assert/strict';
/** Fictional contacts through the real native bridge, including external peers. */
export async function checkContacts({script,click,until,keys,screenshot,command,session,settledHistory}){
  async function root(){for(let i=0;i<3 && await script('return !!document.querySelector(".back-button");');i++)await click('.back-button');}
  async function open(){await script('document.querySelector(".contacts-open").focus();');await keys('\uE007');await until(()=>script('return document.activeElement?.id==="contacts-query";'),'Contact dialog did not receive keyboard focus');}
  async function filter(text,count){await script('const n=document.querySelector("#contacts-query");n.value=arguments[0];n.dispatchEvent(new Event("input",{bubbles:true}));',[text]);await until(()=>script('return document.querySelector(".contacts-status")?.textContent===arguments[0];',[count?`Контакты: ${count}`:'Контакты не найдены']),'Contact filtering did not finish');}
  await command('POST',`/session/${session}/window/rect`,{width:1120,height:760});
  await script('const n=document.querySelector(".account-bar select");n.value="demo";n.dispatchEvent(new Event("change",{bubbles:true}));');
  await until(()=>script('return !document.querySelector(".account-bar select").disabled && document.querySelector(".sidebar-footer").textContent.includes("Подключено");'),'Contact account unavailable');
  await script('window.__contactsReady=false;window.__TAURI_INTERNALS__.invoke("execute",{request:{kind:"demo_contacts",account:"demo"},connection:document.querySelector(".sidebar-footer").dataset.connection}).then(()=>window.__contactsReady=true);');
  await until(()=>script('return window.__contactsReady;'),'Contact fixtures unavailable');await root();await click('.chat-list-row[data-dialog-id="1"] .chat-button');await settledHistory();
  await script('const n=document.querySelector("#message");n.value="Synthetic contact source draft";n.dispatchEvent(new Event("input",{bubbles:true}));');
  await command('POST',`/session/${session}/window/rect`,{width:390,height:760});await settledHistory();await root();await open();
  await until(()=>script('return document.querySelector(".contacts-status")?.textContent==="Контакты: 264";'),'Native contacts did not load');
  assert(await script('return document.querySelectorAll(".contact-row").length<20 && !document.querySelector(".contact-row b") && document.querySelector(".contact-row").textContent.includes("<b>");'),'Contacts were not virtualized or parsed markup');
  await script('document.querySelector(".contacts-results").focus();');await keys('\uE010');
  await until(()=>script('return parseInt(document.querySelector(".contacts-results ol").style.height,10)>=7200;'),'First contact End did not auto-page');
  await keys('\uE010');await until(()=>script('return parseInt(document.querySelector(".contacts-results ol").style.height,10)>=10800;'),'Second contact End was blocked by avatar renewal');
  for(let i=0;i<6 && await script('return !!document.querySelector(".contacts-more");');i++){await click('.contacts-more');await until(()=>script('return !document.querySelector(".contacts-more") || !document.querySelector(".contacts-more").disabled;'),'Contact page did not finish');}
  await until(()=>script('return !document.querySelector(".contacts-more");'),'Contact pagination did not terminate');
  await script('document.querySelector(".contacts-results").focus();');await keys('\uE010');
  await until(()=>script('return document.activeElement?.dataset.contactId==="12";'),'End did not focus the final contact');
  await until(()=>script('return document.querySelector(".contacts-status")?.textContent==="Контакты: 264";'),'Visible contact avatar renewal did not settle');
  assert(await script('const n=document.querySelector(".contacts-modal").getBoundingClientRect();return document.querySelectorAll(".contact-row").length<20 && n.left>=0 && n.right<=innerWidth && document.documentElement.scrollWidth<=innerWidth;'),'Narrow contacts overflowed');await screenshot('tauri-contacts-narrow.png');
  await filter('@DEMO_ANNA',1);await until(()=>script('const n=document.querySelector(".contact-row img");return n?.complete && n.naturalWidth>0;'),'Contact avatar did not render');await screenshot('tauri-contact-filter-narrow.png');
  await script('document.querySelector("#contacts-query").focus();');await keys('\uE007');
  await until(()=>script('return !document.querySelector(".contacts-modal") && document.querySelector(".conversation-header h2")?.textContent==="Анна Соколова" && document.activeElement?.id==="message";'),'Contact activation lost the external chat or composer focus');
  await root();await click('.chat-list-row[data-dialog-id="1"] .chat-button');await settledHistory();assert.equal(await script('return document.querySelector("#message").value;'),'Synthetic contact source draft','Contact selection lost the source draft');
  await root();await open();await until(()=>script('return document.querySelector(".contacts-status")?.textContent==="Контакты: 264";'),'Contacts did not reopen');
  await filter('+000 (000) 000-10',1);await click('.refresh-contacts');await until(()=>script('return !document.querySelector(".refresh-contacts").disabled && document.querySelector(".contacts-status").textContent==="Контакты: 1";'),'Forced refresh did not keep contact filtering');
  await filter('ZZZ',1);assert(await script('return document.querySelector(".contact-row").disabled && document.querySelector(".contact-row").textContent.includes("Недоступен");'),'Unavailable contact remained actionable');
  await filter('No synthetic match',0);await keys('\uE00C');assert(await script('return document.activeElement?.matches(".contacts-open");'),'Closing contacts did not restore its opener');
  const connection=await script('return document.querySelector(".sidebar-footer").dataset.connection;');await command('POST',`/session/${session}/refresh`,{});
  await until(()=>script('return document.querySelector(".sidebar-footer")?.textContent.includes("Подключено") && !document.querySelector(".contacts-open").disabled;'),'Reloaded contact session unavailable');assert.equal(await script('return document.querySelector(".sidebar-footer").dataset.connection;'),connection);
  await open();await until(()=>script('return document.querySelector(".contacts-status")?.textContent==="Контакты: 264";'),'Contacts unavailable after renderer reload');await keys('\uE00C');
  await script('const n=document.querySelector(".account-bar select");n.value="demo-work";n.dispatchEvent(new Event("change",{bubbles:true}));');await until(()=>script('return !document.querySelector(".contacts-open").disabled;'),'Second contact account unavailable');
  await open();await until(()=>script('return document.querySelector(".contacts-status")?.textContent==="Контакты: 3";'),'Contact fixtures crossed accounts');await keys('\uE00C');
}
