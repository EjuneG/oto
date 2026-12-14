import { playlistCategories } from '@/utils/staticData';
import shortcuts from '@/utils/shortcuts';
import { LOCAL_OPERATOR } from '@/utils/auth';

const enabledPlaylistCategories = playlistCategories
  .filter(c => c.enable)
  .map(c => c.name);

let localStorage = {
  player: {},
  settings: {
    lang: null,
    musicLanguage: 'all',
    musicQuality: 320000,
    lyricFontSize: 28,
    outputDevice: 'default',
    showPlaylistsByAppleMusic: false,
    enableUnblockNeteaseMusic: true,
    automaticallyCacheSongs: true,
    cacheLimit: 2048, // 2GB default for LRU cache tier
    enableReversedMode: false,
    nyancatStyle: false,
    showLyricsTranslation: true,
    lyricTranslationLang: 'zh-CN',
    lyricsBackground: false,
    enableOsdlyricsSupport: false,
    closeAppOption: 'minimizeToTray',
    enableDiscordRichPresence: false,
    enableGlobalShortcut: true,
    showLibraryDefault: true,
    subTitleDefault: false,
    linuxEnableCustomTitlebar: false,
    trayIconTheme: 'auto',
    enabledPlaylistCategories,
    proxyConfig: {
      protocol: 'noProxy',
      server: '',
      port: null,
    },
    enableRealIP: false,
    realIP: null,
    shortcuts: shortcuts,
  },
  data: {
    user: LOCAL_OPERATOR,
    likedSongPlaylistID: 1,
    lastRefreshCookieDate: 0,
    loginMode: 'account',
  },
};

export default localStorage;
