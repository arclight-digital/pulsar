(() => { for (const [a, how] of global._pulsarGateHide ?? [])
  how === 'shadow' ? a.set_style(SHOWN ? null : 'box-shadow: none;') : (a.opacity = SHOWN ? 255 : 0); return 1; })()