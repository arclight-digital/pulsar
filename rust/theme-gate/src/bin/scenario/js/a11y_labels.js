(() => {
  const out = [];
  const keep = global._pulsarGateHide = [];
  const rect = a => {
    const [x, y] = a.get_transformed_position();
    const [w, h] = a.get_transformed_size();
    return [x, y, w, h].map(Math.round);
  };
  const rgba = (c, mul) => [c.red, c.green, c.blue, (c.alpha / 255) * mul];
  // Only skip disabled interactive controls (WCAG 1.4.3 exempts inactive UI
  // controls like a pinned Dark Style toggle) and other-month calendar padding;
  // non-reactive layout boxes (BoxPointer, StBoxLayout) carry :insensitive in St
  // even though their active children do not.
  const disabled = a => {
    for (let p = a; p; p = p.get_parent?.()) {
      if (p.has_style_class_name?.('calendar-other-month-day')) return true;
      if (p.has_style_pseudo_class?.('insensitive') && (
          p.has_style_class_name?.('quick-toggle') ||
          p.has_style_class_name?.('button') ||
          p.has_style_class_name?.('icon-button') ||
          p.has_style_class_name?.('popup-menu-item') ||
          p.has_style_class_name?.('calendar-day')))
        return true;
    }
    return false;
  };
  const walk = (a, op) => {
    if (!a.visible || !a.is_mapped()) return;
    const cur = op * (a.opacity / 255);
    if (cur <= 0.01) return;
    if (disabled(a)) return;
    const node = a.get_theme_node?.();
    const r = rect(a);
    if (r[2] >= 2 && r[3] >= 2) {
      if (a.clutter_text !== undefined && a.text && a.text.trim()) {
        const font = node.get_font();
        const pt = font.get_size() / 1024;
        const bold = font.get_weight() >= 700;
        out.push({
          name: a.style_class || a.text.trim().slice(0, 24),
          text: a.text.trim().slice(0, 40),
          rect: r,
          color: rgba(node.get_foreground_color(), cur),
          size: pt,
          bold,
        });
        keep.push([a, 'opacity']);
      }
      if (a.gicon !== undefined && a.icon_size !== undefined && (a.gicon || a.icon_name)) {
        out.push({
          name: 'icon ' + (a.get_parent()?.style_class || a.style_class || ''),
          text: '',
          rect: r,
          color: rgba(node.get_foreground_color(), cur),
          size: 0,
          graphic: true,
        });
        keep.push([a, 'opacity']);
      }
      const sh = node?.get_box_shadow?.();
      if (sh && sh.inset && a.has_style_pseudo_class?.('focus')) {
        out.push({
          name: 'focus ring ' + (a.style_class || ''),
          text: '',
          rect: r,
          color: rgba(sh.color, cur),
          size: 0,
          graphic: true,
          ring: Math.max(1, Math.round(sh.spread)),
        });
        keep.push([a, 'shadow']);
      }
    }
    for (const c of a.get_children?.() ?? []) walk(c, cur);
  };
  walk(ROOT, 1);
  return JSON.stringify(out);
})()
