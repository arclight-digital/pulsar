(() => {
  const g = Main.extensionManager.lookup('pulsar-theme@arclight.digital')?.stateObj?._glass;
  globalThis.__gate ??= {frames: 0};
  if (!__gate.paintId) __gate.paintId = global.stage.connect('before-paint', () => __gate.frames++);
  const game = () => global.get_window_actors().find(a => a.meta_window.get_title() === 'GateGame');
  const app = id => global.get_window_actors().find(a => a.meta_window.get_gtk_application_id?.() === id &&
    !a.meta_window.get_transient_for());
  const count = e => { if (!e) return null; if (!e.__gateBlur) { const f = e._blur; e.__gateBlur = 0;
    e._blur = function (...a) { this.__gateBlur++; return f.apply(this, a); }; } return e; };
  const backdrop = id => g?._windows.get(app(id))?._backdrop;
  WHAT
})()