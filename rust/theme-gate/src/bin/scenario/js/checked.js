(() => { const out = []; const walk = a => {
  if (a.has_style_class_name?.('quick-toggle') && a.is_mapped()) {
    const had = a.has_style_pseudo_class('checked');
    if (!had) a.add_style_pseudo_class('checked');
    a.ensure_style();
    const c = a.get_theme_node().get_background_color();
    out.push('#' + [c.red, c.green, c.blue].map(v => v.toString(16).padStart(2, '0')).join(''));
    if (!had) { a.remove_style_pseudo_class('checked'); a.ensure_style(); }
  }
  a.get_children().forEach(walk); };
  walk(Main.panel.statusArea.quickSettings.menu.actor); return JSON.stringify(out); })()