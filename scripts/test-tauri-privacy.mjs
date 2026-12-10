import assert from 'node:assert/strict';
import {spawnSync} from 'node:child_process';
/** Four fictional privacy rows through actual WebKit, native snapshots and Telegram-result projection. */
export async function checkPrivacy({script,click,input,until,keys,screenshot,command,session,settledHistory}) {
  const row=key=>`[data-privacy-key="${key}"]`;
  async function root(){for(let i=0;i<3 && await script('return !!document.querySelector(".back-button");');i++)await click('.back-button');}
  async function activate(selector){await script('document.querySelector(arguments[0]).focus();',[selector]);await keys('\uE007');}
  async function ready(){await until(()=>script('return document.querySelectorAll(".privacy-content section").length===4 && !document.querySelector(".privacy-content [aria-busy=true]");'),'Privacy rows did not settle');}
  async function select(key,value){await script('const n=document.querySelector(arguments[0]);n.value=arguments[1];n.dispatchEvent(new Event("change",{bubbles:true}));',[`${row(key)} select`,value]);}
  async function save(key){await activate(`${row(key)} .privacy-save`);await ready();}
  async function value(key){return script('return document.querySelector(arguments[0]).value;',[`${row(key)} select`]);}
  async function feedback(key,text){await until(()=>script('return document.querySelector(arguments[0])?.textContent.includes(arguments[1]);',[`${row(key)} .privacy-status`,text]),`Privacy status missing: ${text}`);}
  async function external(key,change){await script('window.__privacyFixture=null;window.__TAURI_INTERNALS__.invoke("execute",{request:{kind:"demo_privacy",account:"demo",key:arguments[0],change:arguments[1]},connection:document.querySelector(".sidebar-footer").dataset.connection}).then(()=>window.__privacyFixture=true,error=>window.__privacyFixture=String(error));',[key,change]);await until(()=>script('return window.__privacyFixture!==null;'),'Privacy fixture did not finish');assert.equal(await script('return window.__privacyFixture;'),true);}
  await command('POST',`/session/${session}/window/rect`,{width:1120,height:760});
  await script('const n=document.querySelector(".account-bar select");n.value="demo";n.dispatchEvent(new Event("change",{bubbles:true}));');
  await until(()=>script('return !document.querySelector(".privacy-open").disabled;'),'Privacy account unavailable');await root();
  await click('.chat-list-row[data-dialog-id="1"] .chat-button');await settledHistory();await input('#message','Synthetic privacy source draft');await root();
  if(process.env.GDK_BACKEND==='x11'){const found=spawnSync('xdotool',['search','--onlyvisible','--name','^tgrust Preview$'],{encoding:'utf8'});assert.equal(found.status,0,found.stderr);assert.equal(spawnSync('xdotool',['windowfocus','--sync',found.stdout.trim().split('\n')[0]]).status,0);}
  await until(()=>script('return document.hasFocus();'),'The private window did not receive native focus');
  await activate('.privacy-open');await ready();await command('POST',`/session/${session}/window/rect`,{width:390,height:760});
  assert.equal(await value('phone_number'),'nobody');
  assert.equal(await script('return document.querySelector("[data-privacy-key=added_by_phone] select").options.length;'),2);
  assert(await script('const n=document.querySelector("[data-privacy-key=profile_photo]");return n.querySelector("select").disabled && n.querySelector("select").selectedOptions[0].textContent==="Особые правила" && n.querySelector(".privacy-save").disabled;'),'Special rules became writable');
  await select('last_seen','nobody');assert.deepEqual(await script('const n=document.querySelector("[data-privacy-key=last_seen]");return {value:n.querySelector("select").value,disabled:n.querySelector(".privacy-save").disabled};'),{value:'nobody',disabled:false},'Selecting an editable audience did not enable saving');await save('last_seen');await feedback('last_seen','Сохранено');
  await select('phone_number','contacts');await save('phone_number');await feedback('phone_number','Сохранено');
  assert(await script('return document.querySelector("[data-privacy-key=phone_number] .privacy-detail").textContent.includes("2");'),'Privacy save discarded exception rules');
  await external('phone_number','conflict');await select('phone_number','nobody');await save('phone_number');await feedback('phone_number','другом клиенте');assert.equal(await value('phone_number'),'everyone');
  await external('phone_number','exceptions_changed');await select('phone_number','nobody');await save('phone_number');await feedback('phone_number','изменил правила исключений');assert(await script('return document.querySelector("[data-privacy-key=phone_number] .privacy-detail").textContent.includes("3");'));
  await external('phone_number','different_audience');await select('phone_number','contacts');await save('phone_number');await feedback('phone_number','другой набор правил');assert.equal(await value('phone_number'),'everyone');
  await select('last_seen','everyone');await external('last_seen','read_failure');await activate('.privacy-refresh');await ready();
  assert.equal(await value('last_seen'),'everyone','Failed refresh lost the chosen audience');
  assert(await script('return !!document.querySelector("[data-privacy-key=last_seen] .privacy-error") && !document.querySelector("[data-privacy-key=last_seen] .privacy-save").disabled;'),'Failed refresh discarded its editable baseline');
  assert(await script('return !document.querySelector("[data-privacy-key=phone_number] .privacy-error");'),'One failed row affected another row');
  await activate(`${row('last_seen')} .privacy-retry`);await ready();assert.equal(await value('last_seen'),'nobody');
  assert(await script('const r=document.querySelector(".privacy-modal").getBoundingClientRect();return r.left>=0 && r.right<=innerWidth && document.documentElement.scrollWidth<=innerWidth && document.querySelector(".privacy-modal").contains(document.activeElement);'),'Privacy overflowed a narrow window or lost modal focus');
  await keys('\uE004');assert.deepEqual(await script('return {element:document.activeElement?.className,tag:document.activeElement?.tagName,outline:getComputedStyle(document.activeElement).outlineStyle};'),{element:'privacy-close',tag:'BUTTON',outline:'solid'},'Keyboard navigation lost its visible focus');
  await script('document.querySelector(".privacy-content").scrollTop=0;');await screenshot('tauri-privacy-narrow.png');
  await script('const n=document.querySelector(".privacy-content");n.scrollTop=n.scrollHeight;');await until(()=>script('const n=document.querySelector("[data-privacy-key=profile_photo]").getBoundingClientRect(),v=document.querySelector(".privacy-content").getBoundingClientRect();return n.top>=v.top && n.bottom<=v.bottom+1;'),'Special-rule row was not fully visible');await screenshot('tauri-privacy-special-rules.png');
  await keys('\uE00C');await until(()=>script('return !document.querySelector(".privacy-modal") && document.activeElement?.matches(".privacy-open");'),'Privacy did not close or restore its opener');
  await click('.chat-list-row[data-dialog-id="1"] .chat-button');await settledHistory();assert.equal(await script('return document.querySelector("#message").value;'),'Synthetic privacy source draft');await root();
  await activate('.privacy-open');await ready();assert.equal(await value('phone_number'),'everyone','Reopening lost the saved server value');await keys('\uE00C');
  await script('const n=document.querySelector(".account-bar select");n.value="demo-work";n.dispatchEvent(new Event("change",{bubbles:true}));');await until(()=>script('return !document.querySelector(".privacy-open").disabled;'),'Other privacy account unavailable');
  await activate('.privacy-open');await ready();assert.equal(await value('phone_number'),'nobody','Privacy changes crossed accounts');await keys('\uE00C');
  await command('POST',`/session/${session}/window/rect`,{width:1120,height:760});
}
