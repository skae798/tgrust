export function messageMenu(node: HTMLDetailsElement) {
    const panel = node.querySelector<HTMLElement>(':scope > div')!;
    const close = () => { node.open = false; };
    const outside = (event: PointerEvent) => { if (!node.contains(event.target as Node)) close(); };
    const toggle = () => {
      if (node.open && node.isConnected) {
        panel.showPopover();
        const anchor = node.getBoundingClientRect();
        panel.style.setProperty('--menu-left', `${Math.max(8, Math.min(anchor.right - panel.offsetWidth, window.innerWidth - panel.offsetWidth - 8))}px`);
        panel.style.setProperty('--menu-top', `${Math.max(8, Math.min(anchor.bottom + 5, window.innerHeight - panel.offsetHeight - 8))}px`);
      } else if (panel.matches(':popover-open')) panel.hidePopover();
    };
    node.addEventListener('toggle', toggle); window.addEventListener('pointerdown', outside); window.addEventListener('resize', close);
    return { destroy() { node.removeEventListener('toggle', toggle); window.removeEventListener('pointerdown', outside); window.removeEventListener('resize', close); if (panel.matches(':popover-open')) panel.hidePopover(); } };
  }

export function menuKey(event:KeyboardEvent) {
  const menu=(event.currentTarget as HTMLElement).closest('details')!;
  if(event.key==='Escape' && menu.open){event.preventDefault();event.stopPropagation();menu.open=false;menu.querySelector<HTMLElement>('summary')?.focus();return;}
  if(!['ArrowDown','ArrowUp','Home','End'].includes(event.key))return;
  event.preventDefault();event.stopPropagation();const opening=!menu.open;menu.open=true;
  const focus=()=>{
    if(!menu.isConnected || !menu.open)return;
    const buttons=[...menu.querySelectorAll<HTMLButtonElement>(':scope > div button:not(:disabled)')];
    const index=buttons.indexOf(document.activeElement as HTMLButtonElement);
    const next=event.key==='Home'?0:event.key==='End'?buttons.length-1:index<0?(event.key==='ArrowUp'?buttons.length-1:0):event.key==='ArrowDown'?(index+1)%buttons.length:(index-1+buttons.length)%buttons.length;
    buttons[next]?.focus();
  };
  if(opening)requestAnimationFrame(focus);else focus();
}
