(() => {
  if (global._pulsarQS) return 'already';
  global._pulsarQS = true;
  const qs = Main.panel.statusArea.quickSettings, menu = qs.menu;
  const {Gio, GObject, St} = imports.gi;
  // the top bar as a laptop's: network and volume beside the battery, and
  // not the gate's own unsafe-mode lock (it drives the Shell over Eval)
  qs._unsafeMode.hide();
  for (const n of ['audio-volume-medium-symbolic', 'network-wireless-signal-excellent-symbolic'])
    qs._indicators.insert_child_at_index(new St.Icon({icon_name: n, style_class: 'system-status-icon'}), 0);
  import('resource:///org/gnome/shell/ui/quickSettings.js').then(m => {
    // the battery, and the lock button the gate's session hides
    const sys = qs._system.quickSettingsItems[0];
    sys._powerToggle.set({title: '79%', gicon: new Gio.ThemedIcon({name: 'battery-level-80-symbolic'})});
    sys._powerToggle.visible = true;
    for (const c of sys.child.get_children())
      if (GObject.type_name(c.constructor.$gtype).includes('LockItem')) c.visible = true;
    const dark = qs._darkMode.quickSettingsItems[0];
    const dnd = qs._doNotDisturb.quickSettingsItems[0];
    const slider = (icon, v) => { const s = new m.QuickSlider({iconName: icon}); s.slider.value = v; return s; };
    menu.insertItemBefore(slider('audio-volume-medium-symbolic', 0.6), dark, 2);
    menu.insertItemBefore(slider('display-brightness-symbolic', 0.5), dark, 2);
    for (const t of [
      new m.QuickMenuToggle({title: 'Wi-Fi', subtitle: 'Home', iconName: 'network-wireless-signal-excellent-symbolic', toggleMode: true, checked: true, menuEnabled: true}),
      new m.QuickMenuToggle({title: 'Bluetooth', iconName: 'bluetooth-disabled-symbolic', toggleMode: true, menuEnabled: true}),
      new m.QuickMenuToggle({title: 'Power Mode', subtitle: 'Balanced', iconName: 'power-profile-balanced-symbolic', menuEnabled: true}),
      new m.QuickToggle({title: 'Night Light', iconName: 'night-light-symbolic', toggleMode: true}),
    ])
      menu.insertItemBefore(t, dark);
    const air = new m.QuickToggle({title: 'Airplane Mode', iconName: 'airplane-mode-symbolic', toggleMode: true});
    const next = dnd.get_next_sibling();
    if (next) menu.insertItemBefore(air, next); else menu.addItem(air);
  }).catch(e => logError(e, 'pulsar QS_FULL'));
  return 'ok';
})()