export const COMMAND_IDS = {
  about: "app.about",
  updateComponents: "app.update_components",
  credentials: "app.credentials",
  showPalette: "view.show_command_palette",
  showNotifications: "view.show_notifications",
  recoverSessionComponents: "session.recover_components",
  reconnectNotificationAttachment: "session.reconnect_notification_attachment",
  refreshTasks: "task.refresh",
  openTask: "task.open",
  addHost: "host.add",
  addRoutedHost: "host.add_with_gateways",
  addExistingSession: "session.add_existing",
  forgetSession: "session.forget",
  renameSession: "session.rename",
  newShell: "session.new_shell",
  newTab: "tab.new_shell_here",
  reopenClosedTab: "tab.reopen_closed",
  refreshSessions: "session.refresh",
  switchTab: "tab.switch",
  nextTab: "tab.next",
  previousTab: "tab.previous",
  moveTabLeft: "tab.move_left",
  moveTabRight: "tab.move_right",
  pinTab: "tab.pin",
  unpinTab: "tab.unpin",
  disconnect: "session.disconnect",
  close: "session.close",
  toggleInput: "terminal.toggle_input",
  toggleResize: "terminal.toggle_resize_with_window",
  toggleResizeControl: "terminal.toggle_resize_control",
  reconnect: "terminal.reconnect",
  findTerminal: "terminal.find",
  latestOutput: "terminal.latest_output",
  focus: "terminal.focus",
  restartDaemon: "daemon.restart",
  restartTaskDaemon: "ctl-taskd.restart",
  selectSession: "session.select",
  connectHost: "host.connect",
  configureHost: "host.settings",
  removeHost: "host.remove",
  managePortForwards: "host.port_forwarding",
  saveWorkspace: "workspace.save",
  configureKeybindings: "settings.configure_keybindings",
  reloadKeybindings: "settings.reload_keybindings",
} as const;

export const NUMBERED_TAB_COMMAND_IDS = [
  "tab.select_1",
  "tab.select_2",
  "tab.select_3",
  "tab.select_4",
  "tab.select_5",
  "tab.select_6",
  "tab.select_7",
  "tab.select_8",
  "tab.select_9",
] as const;

export const QUICK_INPUT_IDS = {
  accept: "quick_input.accept",
  cancel: "quick_input.cancel",
  back: "quick_input.back",
} as const;

export const INTERNAL_COMMAND_IDS = {
  showNotificationPane: "notification.show_pane",
} as const;

export const CONFIGURABLE_COMMAND_IDS: readonly string[] = [
  ...Object.values(COMMAND_IDS),
  ...NUMBERED_TAB_COMMAND_IDS,
  ...Object.values(QUICK_INPUT_IDS),
];
