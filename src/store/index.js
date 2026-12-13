import { createStore } from 'vuex';
import state from './state';
import mutations from './mutations';
import actions from './actions';
import getters from './getters';
import Player, {
  NON_PERSISTED_PLAYER_KEYS,
  IPC_RELEVANT_PLAYER_KEYS,
} from '@/utils/Player';
// vuex 自定义插件
import saveToLocalStorage from './plugins/localStorage';
import { getSendSettingsPlugin } from './plugins/sendSettings';

let plugins = [saveToLocalStorage];
if (process.env.IS_ELECTRON === true) {
  let sendSettings = getSendSettingsPlugin();
  plugins.push(sendSettings);
}
const options = {
  state,
  mutations,
  actions,
  getters,
  plugins,
};

const store = createStore(options);

if ([undefined, null].includes(store.state.settings.lang)) {
  const defaultLang = 'en';
  const langMapper = new Map()
    .set('zh', 'zh-CN')
    .set('zh-TW', 'zh-TW')
    .set('en', 'en')
    .set('tr', 'tr');
  store.state.settings.lang =
    langMapper.get(
      langMapper.has(navigator.language)
        ? navigator.language
        : navigator.language.slice(0, 2)
    ) || defaultLang;
  localStorage.setItem('settings', JSON.stringify(store.state.settings));
}

let player = new Player();
player = new Proxy(player, {
  set(target, prop, val) {
    const prev = target[prop];
    target[prop] = val;
    if (prop === '_howler' || prop === '_progress' || prop === '_persistence') {
      return true;
    }
    if (!NON_PERSISTED_PLAYER_KEYS.has(prop)) {
      if (prev !== val || (typeof val === 'object' && val !== null)) {
        target.scheduleSaveToLocalStorage();
      }
    }
    if (IPC_RELEVANT_PLAYER_KEYS.has(prop) && prev !== val) {
      target.scheduleSendSelfToIpcMain();
    }
    return true;
  },
});
store.state.player = player;
if (typeof window !== 'undefined') {
  window.oto = { player: store.state.player };
  window.yesplaymusic = window.oto;
}

export default store;
