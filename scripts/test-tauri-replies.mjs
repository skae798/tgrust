import assert from 'node:assert/strict';
import {spawnSync} from 'node:child_process';

/** Embedded IPC and native keyboard input; every message is synthetic. */
export async function checkReplies({script,click,until,keys,screenshot,command,session,settledHistory}) {
  await script('const s=document.querySelector(".account-bar select");if(s.value!=="demo"){s.value="demo";s.dispatchEvent(new Event("change",{bubbles:true}));}');
  await until(()=>script('return document.querySelector(".account-bar select").value==="demo" && !document.querySelector(".account-bar select").disabled && document.querySelector(".sidebar-footer").textContent.includes("Подключено");'),'Reply account did not connect');
  await script('window.__repliesReady=false;window.__TAURI_INTERNALS__.invoke("execute",{request:{kind:"demo_replies",account:"demo"},connection:document.querySelector(".sidebar-footer").dataset.connection}).then(()=>window.__repliesReady=true);');
  await until(()=>script('return window.__repliesReady;'),'Reply fixture unavailable');
  async function root(){if(await script('return !!document.querySelector(".back-button");'))await click('.back-button');}
  async function openChat(){await root();await script('[...document.querySelectorAll(".chat-button")].find(n=>n.querySelector("strong")?.textContent==="Дизайн-команда").click();');await until(()=>script('const v=document.querySelector(".history");return v?.dataset.historyThrough==="5360" && v.dataset.positioning==="false" && !document.querySelector(".progress-line");'),'Reply source window unavailable');await settledHistory();}
  async function quote(id) {
    await until(()=>script('const n=document.querySelector(`.message[data-message-id="${arguments[0]}"] .reply-link`);if(n){n.scrollIntoView({block:"center"});n.focus();return true;}document.querySelector(".history").scrollTop-=250;return false;',[id]),`Reply quote ${id} unavailable`);
    await settledHistory();
  }
  async function target(id) {
    await until(()=>script('const v=document.querySelector(".history"),n=document.querySelector(`[data-message-anchor="${arguments[0]}"]`);if(!v || !n)return false;const a=v.getBoundingClientRect(),b=n.getBoundingClientRect();return v.dataset.positioning==="false" && v.dataset.jumpMessage===String(arguments[0]) && document.activeElement===n && b.bottom>a.top && b.top<a.bottom;',[id]),`Original ${id} did not receive scoped virtualized focus`);
    const visual=await script('const n=document.querySelector(`[data-message-anchor="${arguments[0]}"]`),s=getComputedStyle(n),p=getComputedStyle(n,"::after");return {page:document.hasFocus(),focused:n.matches(":focus"),outline:s.outlineWidth,outlineStyle:s.outlineStyle,ring:p.borderTopWidth,ringStyle:p.borderTopStyle,content:p.content,width:p.width,height:p.height};',[id]);
    assert(visual.page && visual.focused && ((visual.outlineStyle!=="none" && parseFloat(visual.outline)>=2) || (visual.content!=="none" && visual.ringStyle!=="none" && parseFloat(visual.ring)>=2 && parseFloat(visual.width)>0 && parseFloat(visual.height)>0)),`Original ${id} has no visible focus style: ${JSON.stringify(visual)}`);
    await settledHistory();
  }
  await openChat();await command('POST',`/session/${session}/window/rect`,{width:390,height:760});await settledHistory();
  // Xvfb has no window manager: resizing may leave the pointer-root focus outside
  // the narrow window. Activate only this private test window before keyboard checks.
  if(process.env.GDK_BACKEND==='x11') {
    const found=spawnSync('xdotool',['search','--onlyvisible','--name','^tgrust Preview$'],{encoding:'utf8'});assert.equal(found.status,0,found.stderr);
    const focused=spawnSync('xdotool',['windowfocus','--sync',found.stdout.trim().split('\n')[0]],{encoding:'utf8'});assert.equal(focused.status,0,focused.stderr);
  }
  await until(()=>script('return document.hasFocus();'),'Reply scenario lacks native foreground focus');
  await script('const n=document.querySelector("#message");n.value="Synthetic reply navigation draft";n.dispatchEvent(new Event("input",{bubbles:true}));');
  await quote(5340);
  assert(await script('const n=document.querySelector(`.message[data-message-id="5340"] .reply-link`);return n.textContent.includes("Synthetic <b>author</b>") && !n.textContent.includes("secret") && !n.querySelector("b,script");'),'Quote exposed a text spoiler or parsed markup');
  assert(await script('const n=document.querySelector(`.message[data-message-id="5344"] .reply-quote`);return n?.textContent.includes("<script>Synthetic unlinked quote</script>") && !n.querySelector("script,button");'),'Unlinked quote gained navigation or markup');
  await screenshot('tauri-reply-quote-narrow.png');await keys('\uE007');await target(5020);
  assert(await script('return !!document.querySelector(".history-newer") && document.querySelector("#message").value==="Synthetic reply navigation draft";'),'Jump lost the newer boundary or composer draft');
  await screenshot('tauri-reply-original-narrow.png');
  await quote(5021);await keys('\uE007');await target(5020);
  await openChat();await quote(5348);
  await script('document.querySelector(`.message[data-message-id="5348"] .reply-link`).click();document.querySelector("#message").focus();');
  await until(()=>script('const v=document.querySelector(".history");return v?.dataset.jumpMessage==="4500" && v.dataset.positioning==="false";'),'Reply navigation did not settle after a focus change');
  assert.equal(await script('return document.activeElement?.id;'),'message','Pending navigation stole focus from the composer');
  for(const [id,error] of [[5341,'недоступно']]) {
    await openChat();await quote(id);await keys('\uE007');
    await until(()=>script('return [...document.querySelectorAll(".error-banner")].some(n=>n.textContent.includes(arguments[0]));',[error]),'Missing original was not rejected');
    assert.equal(await script('return document.querySelector(".history").dataset.historyThrough;'),'5360','Failed jump replaced the source history');
  }
  await openChat();await quote(5342);await keys('\uE007');await target(5023);
  assert(await script('const n=document.querySelector(`[data-message-anchor="5023"]`);return !n.querySelector(".open-playback,.open-photo,.reveal-media,video,audio");'),'Timed original navigation opened media');
  await openChat();await quote(5346);await keys('\uE007');await target(5121);
  await until(()=>script('const i=document.querySelector(`.collage-tile[data-message-id="5121"] img`);return i?.complete && i.naturalWidth>0;'),'Original album tile did not decode');await screenshot('tauri-reply-album-target.png');
  await openChat();await quote(5347);
  // Leave in the same JS turn, before native resolution can return.
  await script('document.querySelector(`.message[data-message-id="5347"] .reply-link`).click();document.querySelector(".back-button").click();');
  await until(()=>script('return !document.querySelector(".history");'),'Pending reply navigation did not leave');await openChat();await new Promise(yes=>setTimeout(yes,250));
  assert(await script('const v=document.querySelector(".history");return v.dataset.historyThrough==="5360" && !v.dataset.jumpMessage && document.querySelector("#message").value==="Synthetic reply navigation draft";'),'Old reply navigated a new visit or lost its draft');
  await root();await script('[...document.querySelectorAll(".chat-button")].find(n=>n.querySelector("strong")?.textContent==="Демофорум").click();');
  await until(()=>script('return !!document.querySelector(`.topic-button[data-topic="100"]`);'),'Reply forum topics unavailable');await click('.topic-button[data-topic="100"]');
  await until(()=>script('return !!document.querySelector(`.message[data-message-id="10101"] .reply-link`) && document.querySelector(".history").dataset.positioning==="false";'),'Cross-topic source unavailable');await settledHistory();await quote(10101);await keys('\uE007');await target(10050);
  assert.equal(await script('return document.querySelectorAll(`.message[data-message-id="10101"]`).length;'),0,'Cross-topic reply mixed the source topic into its destination');
  await screenshot('tauri-reply-cross-topic.png');await click('.topic-back');await until(()=>script('return !!document.querySelector(`.topic-button[data-topic="100"]`);'),'Topic list did not reopen');await click('.topic-button[data-topic="100"]');await until(()=>script('return document.querySelector(".history")?.dataset.positioning==="false";'),'Source topic did not settle');await quote(10102);await keys('\uE007');await target(10010);
  assert(await script('return document.querySelector(".conversation-header h2").textContent.includes("Общ") && !document.querySelector(`.message[data-message-id="10050"]`);'),'Reply to General mixed forum topics');
}
