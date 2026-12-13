const SETTINGS_MUTATIONS = new Set([
  'changeLang',
  'changeMusicQuality',
  'changeLyricFontSize',
  'changeOutputDevice',
  'updateSettings',
  'togglePlaylistCategory',
  'updateShortcut',
  'restoreDefaultShortcuts',
]);

const DATA_MUTATIONS = new Set(['updateData']);

export default store => {
  store.subscribe((mutation, state) => {
    if (SETTINGS_MUTATIONS.has(mutation.type)) {
      localStorage.setItem('settings', JSON.stringify(state.settings));
    }
    if (DATA_MUTATIONS.has(mutation.type)) {
      localStorage.setItem('data', JSON.stringify(state.data));
    }
  });
};
