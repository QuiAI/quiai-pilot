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
        visit(owner[key], owner, key);
        return;
      }
      // Intercept the first assignment, then restore an ordinary data property.
      const set = value => {
        Object.defineProperty(owner, key, {value, writable:true, configurable:true, enumerable:true});
        try { visit(value, owner, key); } catch {}
      };
      Object.defineProperty(owner, key, {configurable:true, set});
      undo.push(() => {
        if (Object.getOwnPropertyDescriptor(owner, key)?.set === set) delete owner[key];
      });
    } catch {}
  }
  function instrument(api, owner, key) {
    if (!api || seen.has(api)) return;
    watch(api, "invoke", original => {
      if (typeof original !== "function" || seen.has(api)) return;
      let facade = null;
      const wrapped = new Proxy(original, {
        apply(fn, receiver, args) {
          try {
            let details = "";
            try { details = JSON.stringify(args.slice(1)).slice(0,8192); } catch {}
            report(JSON.stringify([String(args[0]), details]));
          } catch {}
          return Reflect.apply(fn, facade && receiver === facade ? api : receiver, args);
        }
      });
      if (Reflect.set(api, "invoke", wrapped)) {
        seen.add(api);
        undo.push(() => { if (api.invoke === wrapped) Reflect.set(api, "invoke", original); });
        return;
      }
      // Frozen data properties cannot be overridden by a Proxy get trap.
      // Replace only a rebindable reference to a plain bridge, never the original.
      if (!owner || !Object.isFrozen(api)) return;
      const proto = Object.getPrototypeOf(api);
      const slot = Object.getOwnPropertyDescriptor(owner, key);
      if (proto !== Object.prototype && proto !== null) return;
      if (slot?.value !== api || !(slot.writable || slot.configurable)) return;
      const descriptors = Object.getOwnPropertyDescriptors(api);
      if (descriptors.invoke?.value !== original) return;
      descriptors.invoke.value = wrapped;
      facade = Object.freeze(Object.create(proto, descriptors));
      Object.defineProperty(owner, key, {...slot, value:facade});
      seen.add(facade);
      undo.push(() => {
        if (Object.getOwnPropertyDescriptor(owner, key)?.value === facade)
          Object.defineProperty(owner, key, slot);
      });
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
