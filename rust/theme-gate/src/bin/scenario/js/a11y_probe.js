(() => {
  const ext = Main.extensionManager.lookup('pulsar-theme@arclight.digital')?.stateObj;
  const g = ext?._glass ?? null;
  const ui = Main.layoutManager.uiGroup;
  const dir = imports.gi.GLib.build_filenamev([imports.gi.GLib.get_user_state_dir(), 'pulsar-theme', 'shell']);
  const theme = imports.gi.St.ThemeContext.get_for_stage(global.stage).get_theme();
  const sheets = theme.get_custom_stylesheets()
    .filter(f => f && imports.gi.GLib.path_get_dirname(f.get_path()) === dir).length;
  return JSON.stringify({
    ext: !!ext,
    sheets,
    uiGlass: ui.has_style_class_name('pulsar-glass'),
    uiLit: ui.has_style_class_name('pulsar-lit'),
    uiGlow: ui.has_style_class_name('pulsar-glow'),
    panel: !!g?._panel,
    brackets: !!g?._brackets,
    animations: g ? g.animations : null,
    powerOn: g ? g.powerOn : null,
  });
})()
