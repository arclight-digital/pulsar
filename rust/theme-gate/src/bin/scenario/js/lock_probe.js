(() => {
  const ext = Main.extensionManager.lookup('pulsar-theme@arclight.digital')?.stateObj;
  const d = Main.screenShield?._dialog;
  const r = a => { const [x, y] = a.get_transformed_position(); const [w, h] = a.get_transformed_size();
    return [x, y, w, h].map(v => Math.round(v)); };
  const o = {locked: Main.sessionMode.isLocked, glass: !!ext?._glass, lock: !!ext?._lock, dialog: !!d};
  if (d) {
    o.marked = d.has_style_class_name('pulsar-lock-glass');
    o.blurs = [...d._backgroundGroup].map(w => w.get_effect('blur')?.enabled ?? null);
    o.stack = r(d._stack);
    o.screen = r(d._stack.get_parent());
    const g = ext?._lock?._ground;
    o.ground = g && g.get_parent() ? r(g) : null;
    o.dialogSize = r(d);
    o.glasses = d.get_children().filter(a => a.get_effect('pulsar-blur')).length;
  }
  return JSON.stringify(o); })()