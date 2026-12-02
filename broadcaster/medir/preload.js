const { contextBridge, ipcRenderer } = require('electron');

contextBridge.exposeInMainWorld('medir', {
  pronto: () => ipcRenderer.send('medir', 'pronto'),
  fim: (r) => ipcRenderer.send('medir', 'fim', r),
  erro: (m) => ipcRenderer.send('medir', 'erro', m),
});
