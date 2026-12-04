(() => {
  const d = Main.screenShield._dialog;
  const out = [];
  // what LOCK_HIDE takes away for the bare shot: the measured things only,
  // so each is measured against what is really behind it (a field's fill,
  // a notification's ground), not against the wallpaper
  const keep = global._pulsarGateHide = [];
  const rect = a => { const [x, y] = a.get_transformed_position(); const [w, h] = a.get_transformed_size();
    return [x, y, w, h].map(Math.round); };
  const rgba = c => [c.red, c.green, c.blue, c.alpha / 255];
  const walk = a => {
    if (!a.visible || a.get_paint_opacity() === 0) return;
    const node = a.get_theme_node?.();
    // an St.Label (St itself is not in Eval's scope)
    if (a.clutter_text !== undefined && a.text) {
      out.push({name: a.style_class || a.text, text: a.text, rect: rect(a),
                color: rgba(node.get_foreground_color()), size: node.get_font().get_size() / 1024});
      keep.push([a, 'opacity']);
    }
    // an St.Icon: a graphic the user needs (WCAG 1.4.11, 3:1)
    if (a.gicon !== undefined && a.icon_size !== undefined && (a.gicon || a.icon_name)) {
      out.push({name: 'icon ' + (a.get_parent()?.style_class || a.style_class || ''), text: '', rect: rect(a),
                color: rgba(node.get_foreground_color()), size: 0, graphic: true});
      keep.push([a, 'opacity']);
    }
    // the focused field's ring, the only thing that marks it out (1.4.11)
    const sh = node?.get_box_shadow?.();
    if (sh && sh.inset && a.has_style_pseudo_class?.('focus')) {
      out.push({name: 'focus ring ' + (a.style_class || ''), text: '', rect: rect(a),
                color: rgba(sh.color), size: 0, graphic: true, ring: Math.max(1, Math.round(sh.spread))});
      keep.push([a, 'shadow']);
    }
    for (const c of a.get_children()) walk(c);
  };
  walk(ROOT);
  return JSON.stringify(out); })()