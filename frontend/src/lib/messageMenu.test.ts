import {afterEach,expect,it,vi} from 'vitest';
import {messageMenu,menuKey,openMessageMenu} from './messageMenu';
afterEach(()=>vi.unstubAllGlobals());
// Match the browser's visibility constraint while controlling the independent
// details-toggle task and animation-frame queues. Focus on a hidden popover fails.
function fixture(){
  let visible=false,active:unknown=null;const tasks:(()=>void)[]=[];
  const listeners=new Map<string,()=>void>();
  const buttons=[0,1].map(index=>({focus:vi.fn(()=>{if(visible)active=buttons[index];})}));
  const panel={showPopover:vi.fn(()=>visible=true),hidePopover:vi.fn(()=>visible=false),matches:()=>visible,offsetWidth:200,offsetHeight:100,style:{setProperty:vi.fn()}};
  const element={open:false,isConnected:true,querySelector:(selector:string)=>selector===':scope > div'?panel:buttons[0],querySelectorAll:()=>buttons,getBoundingClientRect:()=>({right:220,bottom:80}),addEventListener:(key:string,callback:()=>void)=>listeners.set(key,callback),removeEventListener:(key:string)=>listeners.delete(key)};
  vi.stubGlobal('window',{innerWidth:1000,innerHeight:800,addEventListener:vi.fn(),removeEventListener:vi.fn()});
  vi.stubGlobal('document',{get activeElement(){return active;}});
  vi.stubGlobal('requestAnimationFrame',(callback:()=>void)=>tasks.push(callback));
  const menu=element as unknown as HTMLDetailsElement;const binding=messageMenu(menu);
  return{menu,buttons,binding,panel,frame:()=>tasks.splice(0).forEach(task=>task()),toggle:()=>listeners.get('toggle')!(),active:()=>active};
}
it('focuses the first action when the details toggle arrives after the animation frame',()=>{
  const f=fixture();openMessageMenu(f.menu);f.frame();f.toggle();expect(f.active()).toBe(f.buttons[0]);
});
it('handles the inverse order and an already open context menu without losing focus',()=>{
  const f=fixture();openMessageMenu(f.menu);f.toggle();f.frame();expect(f.active()).toBe(f.buttons[0]);openMessageMenu(f.menu);f.frame();expect(f.active()).toBe(f.buttons[0]);
});
it('does not apply a delayed keyboard focus after close or destroy',()=>{
  for(const destroy of [false,true]){const f=fixture();openMessageMenu(f.menu);if(destroy)f.binding.destroy();else f.menu.open=false;f.frame();if(!destroy)f.toggle();expect(f.buttons[0].focus).not.toHaveBeenCalled();}
});
it('waits for the actual popover when ArrowDown opens a summary menu',()=>{
  const f=fixture();menuKey({key:'ArrowDown',currentTarget:{closest:()=>f.menu},preventDefault:vi.fn(),stopPropagation:vi.fn()} as unknown as KeyboardEvent);f.frame();f.toggle();expect(f.active()).toBe(f.buttons[0]);
});
