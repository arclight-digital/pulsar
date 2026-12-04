(() => { const St = imports.gi.St; const out = {};
  const nm = a => { const id = a.get_name?.() || ''; const c = (a.get_style_class_name?.() || '').trim();
    return (id ? '#' + id : '') + (c ? '.' + c.split(' ').filter(Boolean).join('.') : '') || a.constructor.$gtype?.name || 'actor'; };
  const col = c => (c && c.alpha) ? [c.red, c.green, c.blue, c.alpha].join(',') : null;
  const shadow = n => col(n.get_box_shadow()?.color);
  // only labels, icons and entries draw in their text color; a container's
  // is only what its children inherit
  const leaf = a => a instanceof St.Label || a instanceof St.Icon || a instanceof St.Entry;
  const leaves = (a, path, fn) => a.get_children().forEach((c, i) => {
    if (!c.visible) return;
    const p = path + ' > ' + nm(c) + '[' + i + ']';
    if (c instanceof St.Widget && leaf(c)) fn(c, p);
    leaves(c, p, fn);
  });
  const walk = (a, path, d) => {
    if (!a.visible || d > 60) return;
    if (a instanceof St.Widget && a.is_mapped()) {
      a.ensure_style();
      const n = a.get_theme_node();
      out[path + '|'] = [col(n.get_background_color()), leaf(a) ? col(n.get_foreground_color()) : null,
                         col(n.get_border_color(St.Side.TOP)), shadow(n)];
      if (a.reactive || a.can_focus || a.track_hover) {
        for (const st of ['hover', 'focus', 'active', 'checked', 'selected', 'insensitive']) {
          if (a.has_style_pseudo_class(st)) continue;
          a.add_style_pseudo_class(st);
          a.ensure_style();
          const m = a.get_theme_node();
          out[path + '|' + st] = [col(m.get_background_color()), leaf(a) ? col(m.get_foreground_color()) : null,
                                  col(m.get_border_color(St.Side.TOP)), shadow(m)];
          // what the widget's own text inherits in that state
          leaves(a, path, (c, p) => { c.ensure_style(); out[p + '|' + st + ' (on ' + nm(a) + ')'] =
            [null, col(c.get_theme_node().get_foreground_color()), null, null]; });
          a.remove_style_pseudo_class(st);
          a.ensure_style();
          leaves(a, path, c => c.ensure_style());
        }
      }
    }
    a.get_children().forEach((c, i) => walk(c, path + ' > ' + nm(c) + '[' + i + ']', d + 1));
  };
  walk(ROOT, nm(ROOT), 0); return JSON.stringify(out); })()