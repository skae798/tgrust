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
