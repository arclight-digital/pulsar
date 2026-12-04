(() => {
  const g = Main.extensionManager.lookup('pulsar-theme@arclight.digital')?.stateObj?._glass;
  if (!(g?._surfaces instanceof Map) || !(g?._windows instanceof Map))
    return JSON.stringify([{name: 'glass', error: 'no Glass with _surfaces and _windows: the extension is off, or ' +
      'glass.js renamed its internals (update scenario/js/glass_probe.js)'}]);
  const r = a => { const [x, y] = a.get_transformed_position(); const [w, h] = a.get_transformed_size();
    return [x, y, w, h].map(v => Math.round(v * 100) / 100); };
  const layer = a => a ? {rect: r(a), visible: a.visible, mapped: a.is_mapped()} : null;
  // key: what glass.js files the surface under when it isn't the host;
  // follow: the actor whose fade the glass copies when it isn't the host
  const surf = (name, host, key, follow) => {
    if (!host) return {name, error: 'the Shell has no such actor'};
    const f = follow ?? host;
    const o = {name, kind: 'surface', host: r(host), shown: host.visible && host.is_mapped() && f.visible && f.is_mapped(),
               opacity: f.opacity};
    const s = g._surfaces.get(key ?? host);
    if (!s) return Object.assign(o, {error: 'no glass surface for it'});
    o.box = s._box ? r(s._box) : null;
    // beside: next to the host, or with only other glass between (two
    // surfaces on one host: Alt+Tab's apps and its thumbnails)
    const glassOnly = (m, next) => { let a = m[next](); while (a && a !== host && a.toString().includes('PulsarGlassMirror')) a = a[next](); return a === host; };
    for (const [k, m, next] of [['under', s._under, 'get_next_sibling'], ['over', s._over, 'get_previous_sibling']])
      o[k] = m ? Object.assign(layer(m), {opacity: m.opacity, parent: m.get_parent() === host.get_parent(),
                                          beside: glassOnly(m, next)}) : null;
    o.blur = layer(s._backdrop);
    o.light = layer(s._lightActor);
    return o;
  };
  const win = w => {
    const a = w.get_compositor_private(), f = w.get_frame_rect();
    const o = {name: 'window ' + (w.get_gtk_application_id?.() || w.get_wm_class()) + (w.get_transient_for() ? ' popup' : ''),
               kind: 'window', frame: [f.x, f.y, f.width, f.height], monitor: w.get_monitor(), shown: !!a?.is_mapped()};
    const wg = a && g._windows.get(a);
    if (!wg) return Object.assign(o, {error: 'no window glass for it'});
    o.blur = wg._backdrop ? Object.assign(layer(wg._backdrop), {inWindow: wg._backdrop.get_parent() === a}) : null;
    return o;
  };
  const out = [];
  WHAT
  return JSON.stringify(out); })()