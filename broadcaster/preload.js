const { contextBridge, ipcRenderer } = require('electron');

contextBridge.exposeInMainWorld('capture', {
  listSources: () => ipcRenderer.invoke('list-sources'),
  sourcePicker: () => ipcRenderer.invoke('source-picker'),
  pickSource: () => ipcRenderer.invoke('pick-source'),
  selectSource: (id) => ipcRenderer.invoke('select-source', id),
  serverInfo: (server) => ipcRenderer.invoke('server-info', server),
  discordLogin: (server, clientId) => ipcRenderer.invoke('discord-login', server, clientId),
  me: (server, session) => ipcRenderer.invoke('me', server, session),
  screenAccess: () => ipcRenderer.invoke('screen-access'),
  log: (level, message) => ipcRenderer.send('log', level, String(message)),
  openLogs: () => ipcRenderer.invoke('open-logs'),
  startAudio: () => ipcRenderer.invoke('audio-start'),
  stopAudio: () => ipcRenderer.invoke('audio-stop'),
  onAudio: (cb) => ipcRenderer.on('audio', (_, chunk) => cb(chunk)),
  windowAction: (action) => ipcRenderer.send('window', action),
  version: () => ipcRenderer.invoke('app-version'),
  checkUpdate: () => ipcRenderer.invoke('check-update'),
  installUpdate: () => ipcRenderer.invoke('install-update'),
  onUpdateProgress: (cb) => ipcRenderer.on('update-progress', (_, pct) => cb(pct)),
  // Ajudante nativo: devolve o motivo quando não há; havendo, a porta chega à página por window.postMessage.
  nativeOpen: () => ipcRenderer.invoke('nativo-abrir'),
  // Acesso remoto (remoto.js no processo principal): tela virtual, entrada e drivers.
  remoteStart: () => ipcRenderer.invoke('remoto-ligar'),
  remoteStop: () => ipcRenderer.invoke('remoto-desligar'),
  remoteScreen: (largura, altura, fps) => ipcRenderer.invoke('remoto-tela', largura, altura, fps),
  remoteNoScreen: () => ipcRenderer.invoke('remoto-sem-tela'),
  remoteInput: (events) => ipcRenderer.send('remoto-entrada', events),
  remoteInstall: (which) => ipcRenderer.invoke('remoto-instalar', which),
  onRemoteEvent: (cb) => ipcRenderer.on('remoto-evento', (_, ev) => cb(ev)),
});

// Uma MessagePort não atravessa o contextBridge: vai para a página como mensagem da própria janela.
ipcRenderer.on('nativo-porta', (e) => window.postMessage('laele-nativo', '*', e.ports));
