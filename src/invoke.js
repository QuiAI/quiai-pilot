// Installed by CDP before page scripts. Keep invoke's receiver, promise and errors intact.
(() => {
  const binding = "__BINDING__";
  const report = globalThis[binding];
  if (typeof report !== "function" || report.installed) return;
  const undo = [];
  const seen = new WeakSet();
  function watch(owner, key, visit) {
    if (!owner) return;
    try {
      if (key in owner) {
        visit(owner[key]);
        return;
      }
      // Intercept the first assignment, then restore an ordinary data property.
      const set = value => {
        Object.defineProperty(owner, key, {value, writable:true, configurable:true, enumerable:true});
        visit(value);
      };
      Object.defineProperty(owner, key, {configurable:true, set});
      undo.push(() => {
        if (Object.getOwnPropertyDescriptor(owner, key)?.set === set) delete owner[key];
      });
    } catch {}
  }
  function instrument(api) {
    if (!api || seen.has(api)) return;
    watch(api, "invoke", original => {
      if (typeof original !== "function" || seen.has(api)) return;
      const wrapped = new Proxy(original, {
        apply(fn, receiver, args) {
          try {
            let details = "";
            try { details = JSON.stringify(args.slice(1)).slice(0,8192); } catch {}
            report(JSON.stringify([String(args[0]), details]));
          } catch {}
          return Reflect.apply(fn, receiver, args);
        }
      });
      if (Reflect.set(api, "invoke", wrapped)) {
        seen.add(api);
        undo.push(() => { if (api.invoke === wrapped) Reflect.set(api, "invoke", original); });
      }
    });
  }
  report.installed = () => {
    for (const restore of undo.reverse()) { try { restore(); } catch {} }
    delete globalThis[binding];
  };
  for (const key of ["ipcRenderer", "electronAPI", "__TAURI_INTERNALS__", "__TAURI_IPC__"])
    watch(globalThis, key, instrument);
  watch(globalThis, "electron", value => {
    instrument(value);
    watch(value, "ipcRenderer", instrument);
  });
  watch(globalThis, "__TAURI__", value => {
    instrument(value);
    for (const key of ["core", "tauri"]) watch(value, key, instrument);
  });
})();
